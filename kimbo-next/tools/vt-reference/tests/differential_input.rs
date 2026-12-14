//! The input encoders against Ghostty's, through libghostty-vt's key, mouse,
//! paste and focus encoders.
//!
//! Every case builds the same event and options for both and asserts equal
//! bytes. The key sweep covers every key with every combination of the four
//! modifiers, plus lock keys and right-side modifiers, every action, a set
//! of texts and unshifted characters per key, composing, and every encoder
//! option (all 32 kitty flag sets, all four Option-as-Alt settings, every
//! legacy mode). The terminal cases feed random sequences that change the
//! modes and flags the encoders read, then compare the encoders configured
//! from each terminal's state. A handful of literal checks first make sure
//! the oracle answers at all, so a silent oracle cannot pass.

use kimbo_vt::input::{
    encode_focus, encode_key, encode_mouse, encode_paste, is_safe_paste, is_safe_paste_with,
    CellPos, Key, KeyAction, KeyEvent, KeyOptions, KittyFlags, Mods, MouseAction, MouseButton,
    MouseEvent, MouseFormat, MouseOptions, MouseSize, MouseTracking, OptionAsAlt, PasteOptions,
};
use kimbo_vt::{Config, Mode, Terminal};
use libghostty_vt::focus as gf;
use libghostty_vt::key as gk;
use libghostty_vt::mouse as gm;
use libghostty_vt::paste as gp;
use vt_reference::GhosttyTerminal;

// A small deterministic generator, so a failure reproduces.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }
    fn chance(&mut self, one_in: u64) -> bool {
        self.next().is_multiple_of(one_in)
    }
}

fn escape(b: &[u8]) -> String {
    b.escape_ascii().to_string()
}

// Keys.

struct GhosttyKeys {
    enc: gk::Encoder<'static>,
    ev: gk::Event<'static>,
}

impl GhosttyKeys {
    fn new() -> Self {
        GhosttyKeys {
            enc: gk::Encoder::new().expect("key encoder"),
            ev: gk::Event::new().expect("key event"),
        }
    }

    fn set_options(&mut self, o: &KeyOptions) {
        self.enc
            .set_cursor_key_application(o.cursor_key_application)
            .set_keypad_key_application(o.keypad_key_application)
            .set_ignore_keypad_with_numlock(o.ignore_keypad_with_numlock)
            .set_alt_esc_prefix(o.alt_esc_prefix)
            .set_modify_other_keys_state_2(o.modify_other_keys_state_2)
            .set_kitty_flags(gk::KittyKeyFlags::from_bits_retain(o.kitty_flags.bits()))
            .set_macos_option_as_alt(option_as_alt(o.macos_option_as_alt))
            .set_backarrow_key_mode(o.backarrow_key_mode);
    }

    fn encode(&mut self, e: &KeyEvent<'_>) -> Vec<u8> {
        self.ev
            .set_action(match e.action {
                KeyAction::Press => gk::Action::Press,
                KeyAction::Repeat => gk::Action::Repeat,
                KeyAction::Release => gk::Action::Release,
            })
            .set_key(gk::Key::try_from(e.key as i32).expect("same key table"))
            .set_mods(gk::Mods::from_bits_retain(e.mods.bits()))
            .set_consumed_mods(gk::Mods::from_bits_retain(e.consumed_mods.bits()))
            .set_composing(e.composing)
            .set_utf8(if e.text.is_empty() {
                None
            } else {
                Some(e.text)
            })
            .set_unshifted_codepoint(e.unshifted.unwrap_or('\0'));
        let mut out = Vec::new();
        self.enc
            .encode_to_vec(&self.ev, &mut out)
            .expect("ghostty key encode");
        out
    }
}

fn option_as_alt(o: OptionAsAlt) -> gk::OptionAsAlt {
    match o {
        OptionAsAlt::False => gk::OptionAsAlt::False,
        OptionAsAlt::True => gk::OptionAsAlt::True,
        OptionAsAlt::Left => gk::OptionAsAlt::Left,
        OptionAsAlt::Right => gk::OptionAsAlt::Right,
    }
}

fn kimbo_key(e: &KeyEvent<'_>, o: &KeyOptions) -> Vec<u8> {
    let mut out = Vec::new();
    encode_key(e, o, &mut out);
    out
}

const OPTION_AS_ALT: [OptionAsAlt; 4] = [
    OptionAsAlt::False,
    OptionAsAlt::True,
    OptionAsAlt::Left,
    OptionAsAlt::Right,
];

/// The legacy option sets: the six mode flags in all 64 combinations.
fn legacy_options(bits: u8, option: OptionAsAlt) -> KeyOptions {
    KeyOptions {
        cursor_key_application: bits & 1 != 0,
        keypad_key_application: bits & 2 != 0,
        backarrow_key_mode: bits & 4 != 0,
        ignore_keypad_with_numlock: bits & 8 != 0,
        alt_esc_prefix: bits & 16 != 0,
        modify_other_keys_state_2: bits & 32 != 0,
        kitty_flags: KittyFlags::empty(),
        macos_option_as_alt: option,
    }
}

/// Every combination of shift, ctrl, alt and super, each also with caps
/// lock, num lock, or all four modifiers on the right side.
fn mod_sets() -> Vec<Mods> {
    let mut out = Vec::new();
    for bits in 0..16u16 {
        let base = Mods::from_bits_truncate(bits);
        out.push(base);
        out.push(base | Mods::CAPS_LOCK);
        out.push(base | Mods::NUM_LOCK);
        // Side bits mean something only with their modifier, as from a
        // real keyboard.
        let mut right = base;
        for (m, side) in [
            (Mods::SHIFT, Mods::SHIFT_RIGHT),
            (Mods::CTRL, Mods::CTRL_RIGHT),
            (Mods::ALT, Mods::ALT_RIGHT),
            (Mods::SUPER, Mods::SUPER_RIGHT),
        ] {
            if base.contains(m) {
                right |= side;
            }
        }
        if right != base {
            out.push(right);
        }
    }
    out
}

/// US shifted characters for the keys that have them.
fn us_shifted(c: char) -> Option<char> {
    let s = match c {
        'a'..='z' => return Some(c.to_ascii_uppercase()),
        '1' => '!',
        '2' => '@',
        '3' => '#',
        '4' => '$',
        '5' => '%',
        '6' => '^',
        '7' => '&',
        '8' => '*',
        '9' => '(',
        '0' => ')',
        '-' => '_',
        '=' => '+',
        '[' => '{',
        ']' => '}',
        '\\' => '|',
        ';' => ':',
        '\'' => '"',
        ',' => '<',
        '.' => '>',
        '/' => '?',
        '`' => '~',
        _ => return None,
    };
    Some(s)
}

/// The (text, unshifted) pairs to try for a key: none, its own character,
/// its shifted character, the control character macOS gives with ctrl,
/// characters of other layouts and an IME commit.
fn texts_for(key: Key) -> Vec<(String, Option<char>)> {
    let cp = key.codepoint();
    let mut out: Vec<(String, Option<char>)> = vec![(String::new(), cp), (String::new(), None)];
    if let Some(c) = cp {
        out.push((c.to_string(), Some(c)));
        if let Some(s) = us_shifted(c) {
            out.push((s.to_string(), Some(c)));
        }
        if c.is_ascii_lowercase() {
            out.push(((((c as u8) & 0x1f) as char).to_string(), Some(c)));
        }
        // Option on macOS: another character, the key unshifted.
        out.push(("∑".to_string(), Some(c)));
    }
    // A Russian layout (text and unshifted differ from the US key), a
    // Hungarian key, an emoji with no unshifted, and two characters.
    out.push(("ч".to_string(), Some('ч')));
    out.push(("Ч".to_string(), Some('ч')));
    out.push(("ő".to_string(), Some('ő')));
    out.push(("😀".to_string(), None));
    out.push(("ab".to_string(), None));
    // Control characters as text, as macOS reports some keys.
    out.push(("\x7f".to_string(), None));
    out.push(("\r".to_string(), None));
    out.push(("\x1e".to_string(), None));
    out
}

const ACTIONS: [KeyAction; 3] = [KeyAction::Press, KeyAction::Repeat, KeyAction::Release];

#[test]
fn oracle_answers() {
    let mut g = GhosttyKeys::new();
    g.set_options(&KeyOptions {
        kitty_flags: KittyFlags::DISAMBIGUATE,
        ..KeyOptions::default()
    });
    let shift_enter = KeyEvent {
        key: Key::Enter,
        mods: Mods::SHIFT,
        ..KeyEvent::default()
    };
    assert_eq!(g.encode(&shift_enter), b"\x1b[13;2u");
    g.set_options(&KeyOptions::default());
    assert_eq!(g.encode(&shift_enter), b"\x1b[27;2;13~");
    let ctrl_c = KeyEvent {
        key: Key::KeyC,
        mods: Mods::CTRL,
        text: "c",
        unshifted: Some('c'),
        ..KeyEvent::default()
    };
    assert_eq!(g.encode(&ctrl_c), b"\x03");
}

/// Compare one event under a list of option sets; return the first
/// mismatch.
fn compare_key(g: &mut GhosttyKeys, e: &KeyEvent<'_>, o: &KeyOptions, failures: &mut Vec<String>) {
    let k = kimbo_key(e, o);
    let gh = g.encode(e);
    if k != gh && failures.len() < 40 {
        failures.push(format!(
            "{:?} mods={:?} consumed={:?} action={:?} composing={} text={:?} unshifted={:?} opts={o:?}: kimbo=\"{}\" ghostty=\"{}\"",
            e.key,
            e.mods,
            e.consumed_mods,
            e.action,
            e.composing,
            e.text,
            e.unshifted,
            escape(&k),
            escape(&gh)
        ));
    }
}

/// Keys whose legacy encoding the cursor, keypad, DECBKM and numlock
/// modes can change: the PC-style function keys and the keypad. The other
/// keys depend only on modes 1036 and modifyOtherKeys there.
fn function_key(key: Key) -> bool {
    key.codepoint().is_none() || key.is_keypad() || matches!(key, Key::Tab | Key::Space)
}

/// Every key passing `keys`, with every modifier set in `mods`, every
/// action and every text, under the options `o`.
fn sweep(g: &mut GhosttyKeys, o: &KeyOptions, keys: impl Fn(Key) -> bool, mods: &[Mods]) -> u64 {
    g.set_options(o);
    let mut failures = Vec::new();
    let mut count = 0;
    for key in Key::ALL.into_iter().filter(|k| keys(*k)) {
        let texts = texts_for(key);
        for m in mods {
            for action in ACTIONS {
                for (text, unshifted) in &texts {
                    let e = KeyEvent {
                        action,
                        key,
                        mods: *m,
                        text,
                        unshifted: *unshifted,
                        ..KeyEvent::default()
                    };
                    compare_key(g, &e, o, &mut failures);
                    count += 1;
                }
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} mismatches:\n{}",
        failures.len(),
        failures.join("\n")
    );
    count
}

/// The legacy encoding under every combination of its six modes: all keys
/// for the combinations of modes 1036 and modifyOtherKeys (with the other
/// four modes off and on), the function keys for every combination.
fn legacy_sweep(option: OptionAsAlt) {
    let mut g = GhosttyKeys::new();
    let mods = mod_sets();
    let mut count = 0;
    for bits in 0..64u8 {
        let o = legacy_options(bits, option);
        let all_keys = matches!(bits, 0 | 16 | 32 | 48 | 15 | 63);
        count += sweep(&mut g, &o, |k| all_keys || function_key(k), &mods);
    }
    eprintln!("legacy {option:?}: {count} key cases compared");
}

/// The kitty encoding under the flag sets in `flags` (the legacy modes do
/// not change it; two sets check that).
fn kitty_sweep(option: OptionAsAlt, flags: std::ops::Range<u8>) {
    let mut g = GhosttyKeys::new();
    let mods = mod_sets();
    let mut count = 0;
    for f in flags {
        let o = KeyOptions {
            kitty_flags: KittyFlags::from_bits_truncate(f),
            ..legacy_options(if f % 8 == 1 { 63 } else { 16 }, option)
        };
        count += sweep(&mut g, &o, |_| true, &mods);
    }
    eprintln!("kitty {option:?}: {count} key cases compared");
}

#[test]
fn keys_legacy_option_not_alt_match_ghostty() {
    legacy_sweep(OptionAsAlt::False);
}

#[test]
fn keys_legacy_option_as_alt_match_ghostty() {
    legacy_sweep(OptionAsAlt::True);
}

#[test]
fn keys_kitty_option_not_alt_match_ghostty() {
    kitty_sweep(OptionAsAlt::False, 1..16);
}

#[test]
fn keys_kitty_option_not_alt_more_flags_match_ghostty() {
    kitty_sweep(OptionAsAlt::False, 16..32);
}

#[test]
fn keys_kitty_option_as_alt_match_ghostty() {
    kitty_sweep(OptionAsAlt::True, 1..16);
}

#[test]
fn keys_kitty_option_as_alt_more_flags_match_ghostty() {
    kitty_sweep(OptionAsAlt::True, 16..32);
}

/// One Option key as Alt: only events with alt differ from the settings
/// above, so those, left and right, under a choice of legacy and kitty
/// option sets.
#[test]
fn keys_one_option_key_as_alt_match_ghostty() {
    let mut g = GhosttyKeys::new();
    let mods: Vec<Mods> = mod_sets()
        .into_iter()
        .filter(|m| m.contains(Mods::ALT))
        .collect();
    for option in [OptionAsAlt::Left, OptionAsAlt::Right] {
        for bits in [0u8, 16, 32, 48] {
            sweep(&mut g, &legacy_options(bits, option), |_| true, &mods);
        }
        for f in [1u8, 3, 8, 9, 16, 17, 24, 31] {
            let o = KeyOptions {
                kitty_flags: KittyFlags::from_bits_truncate(f),
                ..legacy_options(16, option)
            };
            sweep(&mut g, &o, |_| true, &mods);
        }
    }
}

#[test]
fn keys_with_consumed_mods_and_composing_match_ghostty() {
    consumed_and_composing(&[OptionAsAlt::False, OptionAsAlt::True]);
}

#[test]
fn keys_with_consumed_mods_and_composing_one_option_key_match_ghostty() {
    consumed_and_composing(&[OptionAsAlt::Left, OptionAsAlt::Right]);
}

fn consumed_and_composing(options: &[OptionAsAlt]) {
    let mut g = GhosttyKeys::new();
    let mods = mod_sets();
    let mut failures = Vec::new();
    let consumed_sets = [Mods::SHIFT, Mods::ALT, Mods::SHIFT | Mods::ALT, Mods::CTRL];
    let mut sets = Vec::new();
    for &option in options {
        for bits in [0u8, 16, 32, 48, 0b11_1111] {
            sets.push(legacy_options(bits, option));
        }
        for flags in [1u8, 3, 5, 8, 9, 15, 16, 24, 31] {
            sets.push(KeyOptions {
                kitty_flags: KittyFlags::from_bits_truncate(flags),
                ..legacy_options(16, option)
            });
        }
    }
    for o in &sets {
        g.set_options(o);
        for key in Key::ALL {
            let texts = texts_for(key);
            for m in &mods {
                for action in ACTIONS {
                    for (text, unshifted) in &texts {
                        for consumed in consumed_sets {
                            let e = KeyEvent {
                                action,
                                key,
                                mods: *m,
                                consumed_mods: consumed & *m,
                                text,
                                unshifted: *unshifted,
                                ..KeyEvent::default()
                            };
                            compare_key(&mut g, &e, o, &mut failures);
                        }
                        let e = KeyEvent {
                            action,
                            key,
                            mods: *m,
                            composing: true,
                            text,
                            unshifted: *unshifted,
                            ..KeyEvent::default()
                        };
                        compare_key(&mut g, &e, o, &mut failures);
                    }
                }
            }
        }
        assert!(
            failures.is_empty(),
            "{} mismatches:\n{}",
            failures.len(),
            failures.join("\n")
        );
    }
}

/// Random events over the whole space, with any text.
#[test]
fn random_key_events_match_ghostty() {
    let mut g = GhosttyKeys::new();
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let texts = [
        "", "a", "A", "z", "1", "!", " ", "@", "_", "~", "\\", "é", "ß", "∑", "ф", "Ч", "😀", "ab",
        "\x00", "\x03", "\x08", "\x09", "\x0d", "\x1b", "\x7f", "a\n", "\u{f700}", "界",
    ];
    let unshifted = [
        None,
        Some('a'),
        Some('A'),
        Some('1'),
        Some('ч'),
        Some('\r'),
        Some('\x08'),
        Some('@'),
        Some('ő'),
        Some(' '),
    ];
    let mut failures = Vec::new();
    for _ in 0..1_000_000 {
        let o = KeyOptions {
            kitty_flags: if rng.chance(2) {
                KittyFlags::empty()
            } else {
                KittyFlags::from_bits_truncate(rng.below(32) as u8)
            },
            ..legacy_options(rng.below(64) as u8, *rng.pick(&OPTION_AS_ALT))
        };
        let e = KeyEvent {
            action: *rng.pick(&ACTIONS),
            key: *rng.pick(&Key::ALL),
            mods: Mods::from_bits_truncate(rng.below(1024) as u16),
            consumed_mods: Mods::from_bits_truncate(rng.below(1024) as u16),
            composing: rng.chance(8),
            text: rng.pick(&texts),
            unshifted: *rng.pick(&unshifted),
        };
        g.set_options(&o);
        compare_key(&mut g, &e, &o, &mut failures);
    }
    assert!(
        failures.is_empty(),
        "{} mismatches:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

// Mouse.

struct GhosttyMouse {
    enc: gm::Encoder<'static>,
    ev: gm::Event<'static>,
}

impl GhosttyMouse {
    fn new() -> Self {
        GhosttyMouse {
            enc: gm::Encoder::new().expect("mouse encoder"),
            ev: gm::Event::new().expect("mouse event"),
        }
    }

    fn set_options(&mut self, o: &MouseOptions) {
        self.enc
            .set_tracking_mode(match o.tracking {
                MouseTracking::None => gm::TrackingMode::None,
                MouseTracking::X10 => gm::TrackingMode::X10,
                MouseTracking::Normal => gm::TrackingMode::Normal,
                MouseTracking::Button => gm::TrackingMode::Button,
                MouseTracking::Any => gm::TrackingMode::Any,
            })
            .set_format(format(o.format))
            .set_any_button_pressed(o.any_button_pressed);
        self.enc
            .set_size(gm::EncoderSize {
                screen_width: o.size.screen_width,
                screen_height: o.size.screen_height,
                cell_width: o.size.cell_width,
                cell_height: o.size.cell_height,
                padding_top: o.size.padding_top,
                padding_bottom: o.size.padding_bottom,
                padding_right: o.size.padding_right,
                padding_left: o.size.padding_left,
            })
            .expect("mouse size");
    }

    fn encode(&mut self, e: &MouseEvent) -> Vec<u8> {
        self.ev
            .set_action(match e.action {
                MouseAction::Press => gm::Action::Press,
                MouseAction::Release => gm::Action::Release,
                MouseAction::Motion => gm::Action::Motion,
            })
            .set_button(e.button.map(button))
            .set_mods(gk::Mods::from_bits_retain(e.mods.bits()))
            .set_position(gm::Position { x: e.x, y: e.y });
        let mut out = Vec::new();
        self.enc
            .encode_to_vec(&self.ev, &mut out)
            .expect("ghostty mouse encode");
        out
    }
}

fn format(f: MouseFormat) -> gm::Format {
    match f {
        MouseFormat::X10 => gm::Format::X10,
        MouseFormat::Utf8 => gm::Format::Utf8,
        MouseFormat::Sgr => gm::Format::Sgr,
        MouseFormat::Urxvt => gm::Format::Urxvt,
        MouseFormat::SgrPixels => gm::Format::SgrPixels,
    }
}

fn button(b: MouseButton) -> gm::Button {
    match b {
        MouseButton::Unknown => gm::Button::Unknown,
        MouseButton::Left => gm::Button::Left,
        MouseButton::Right => gm::Button::Right,
        MouseButton::Middle => gm::Button::Middle,
        MouseButton::Four => gm::Button::Four,
        MouseButton::Five => gm::Button::Five,
        MouseButton::Six => gm::Button::Six,
        MouseButton::Seven => gm::Button::Seven,
        MouseButton::Eight => gm::Button::Eight,
        MouseButton::Nine => gm::Button::Nine,
        MouseButton::Ten => gm::Button::Ten,
        MouseButton::Eleven => gm::Button::Eleven,
    }
}

const TRACKINGS: [MouseTracking; 5] = [
    MouseTracking::None,
    MouseTracking::X10,
    MouseTracking::Normal,
    MouseTracking::Button,
    MouseTracking::Any,
];
const FORMATS: [MouseFormat; 5] = [
    MouseFormat::X10,
    MouseFormat::Utf8,
    MouseFormat::Sgr,
    MouseFormat::Urxvt,
    MouseFormat::SgrPixels,
];
const BUTTONS: [Option<MouseButton>; 13] = [
    None,
    Some(MouseButton::Unknown),
    Some(MouseButton::Left),
    Some(MouseButton::Right),
    Some(MouseButton::Middle),
    Some(MouseButton::Four),
    Some(MouseButton::Five),
    Some(MouseButton::Six),
    Some(MouseButton::Seven),
    Some(MouseButton::Eight),
    Some(MouseButton::Nine),
    Some(MouseButton::Ten),
    Some(MouseButton::Eleven),
];
const MOUSE_ACTIONS: [MouseAction; 3] = [
    MouseAction::Press,
    MouseAction::Release,
    MouseAction::Motion,
];

fn sizes() -> [MouseSize; 4] {
    [
        // Ghostty's test size.
        MouseSize {
            screen_width: 1000,
            screen_height: 1000,
            cell_width: 1,
            cell_height: 1,
            ..MouseSize::default()
        },
        // A Retina pane with padding on every side.
        MouseSize {
            screen_width: 1604,
            screen_height: 1010,
            cell_width: 16,
            cell_height: 34,
            padding_top: 4,
            padding_bottom: 6,
            padding_left: 8,
            padding_right: 12,
        },
        // Padding larger than the view: the grid is one cell.
        MouseSize {
            screen_width: 20,
            screen_height: 20,
            cell_width: 10,
            cell_height: 10,
            padding_top: 15,
            padding_bottom: 15,
            padding_left: 15,
            padding_right: 15,
        },
        // A grid far past 223 columns.
        MouseSize {
            screen_width: 4000,
            screen_height: 3000,
            cell_width: 7,
            cell_height: 9,
            padding_left: 3,
            padding_top: 2,
            ..MouseSize::default()
        },
    ]
}

/// Positions in, at the edges of and outside each view, fractional too.
fn positions(size: &MouseSize) -> Vec<(f32, f32)> {
    let w = size.screen_width as f32;
    let h = size.screen_height as f32;
    let xs = [
        -50.0,
        -1.0,
        -0.4,
        0.0,
        0.5,
        3.0,
        9.99,
        10.0,
        15.5,
        222.0,
        223.0,
        300.7,
        w - 1.0,
        w,
        w + 0.5,
        w + 40.0,
    ];
    let ys = [-3.0, 0.0, 1.5, 33.9, 34.0, h - 0.5, h, h + 2.0];
    let mut out = Vec::new();
    for x in xs {
        for y in ys {
            out.push((x, y));
        }
    }
    out
}

fn mod_bits() -> [Mods; 8] {
    [
        Mods::empty(),
        Mods::SHIFT,
        Mods::ALT,
        Mods::CTRL,
        Mods::SUPER,
        Mods::SHIFT | Mods::ALT | Mods::CTRL,
        Mods::SHIFT | Mods::CTRL | Mods::CAPS_LOCK,
        Mods::all(),
    ]
}

#[test]
fn mouse_oracle_answers() {
    let mut g = GhosttyMouse::new();
    g.set_options(&MouseOptions {
        tracking: MouseTracking::Any,
        format: MouseFormat::Sgr,
        size: sizes()[0],
        any_button_pressed: false,
    });
    let e = MouseEvent {
        action: MouseAction::Release,
        button: Some(MouseButton::Right),
        mods: Mods::empty(),
        x: 4.0,
        y: 5.0,
    };
    assert_eq!(g.encode(&e), b"\x1b[<2;5;6m");
}

/// Every tracking mode, format, button, action and modifier set at
/// positions in and around four view geometries, with a button held and
/// not; without motion deduplication.
#[test]
fn mouse_matches_ghostty_exhaustively() {
    let mut g = GhosttyMouse::new();
    let mut failures = Vec::new();
    let mut count = 0u64;
    for size in sizes() {
        let pos = positions(&size);
        for tracking in TRACKINGS {
            for format in FORMATS {
                for pressed in [false, true] {
                    let o = MouseOptions {
                        tracking,
                        format,
                        size,
                        any_button_pressed: pressed,
                    };
                    g.set_options(&o);
                    for button in BUTTONS {
                        for action in MOUSE_ACTIONS {
                            for mods in mod_bits() {
                                for (x, y) in &pos {
                                    let e = MouseEvent {
                                        action,
                                        button,
                                        mods,
                                        x: *x,
                                        y: *y,
                                    };
                                    let mut k = Vec::new();
                                    encode_mouse(&e, &o, None, &mut k);
                                    let gh = g.encode(&e);
                                    count += 1;
                                    if k != gh && failures.len() < 40 {
                                        failures.push(format!(
                                            "{e:?} {o:?}: kimbo=\"{}\" ghostty=\"{}\"",
                                            escape(&k),
                                            escape(&gh)
                                        ));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} mismatches:\n{}",
        failures.len(),
        failures.join("\n")
    );
    eprintln!("mouse cases compared: {count}");
}

/// Motion deduplication: random walks through cells, with Ghostty's
/// encoder tracking its last cell and kimbo's caller keeping it, forgetting
/// it where Ghostty does (a change of size, mode or format).
#[test]
fn mouse_motion_dedup_matches_ghostty() {
    let mut g = GhosttyMouse::new();
    g.enc.set_track_last_cell(true);
    let mut rng = Rng(0x2545_f491_4f6c_dd1d);
    let mut last: Option<CellPos> = None;
    let all_sizes = sizes();
    let mut o = MouseOptions {
        tracking: MouseTracking::Any,
        format: MouseFormat::Sgr,
        size: all_sizes[1],
        any_button_pressed: false,
    };
    g.set_options(&o);
    let mut failures = Vec::new();
    for step in 0..200_000 {
        if rng.chance(500) {
            let next = MouseOptions {
                tracking: *rng.pick(&TRACKINGS),
                format: *rng.pick(&FORMATS),
                size: *rng.pick(&all_sizes),
                any_button_pressed: rng.chance(2),
            };
            if next.tracking != o.tracking || next.format != o.format || next.size != o.size {
                last = None;
            }
            o = next;
            g.set_options(&o);
        }
        let w = o.size.screen_width as f32;
        let h = o.size.screen_height as f32;
        let e = MouseEvent {
            action: if rng.chance(10) {
                *rng.pick(&MOUSE_ACTIONS)
            } else {
                MouseAction::Motion
            },
            button: *rng.pick(&BUTTONS[..5]),
            mods: *rng.pick(&mod_bits()),
            x: (rng.below((w as usize) + 40) as f32) - 20.0 + 0.25,
            y: (rng.below((h as usize) + 40) as f32) - 20.0 + 0.75,
        };
        let mut k = Vec::new();
        encode_mouse(&e, &o, Some(&mut last), &mut k);
        let gh = g.encode(&e);
        if k != gh && failures.len() < 40 {
            failures.push(format!(
                "step {step} {e:?} {o:?}: kimbo=\"{}\" ghostty=\"{}\"",
                escape(&k),
                escape(&gh)
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{} mismatches:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

// Paste and focus.

fn ghostty_paste(data: &[u8], bracketed: bool) -> Vec<u8> {
    let mut data = data.to_vec();
    let mut buf = vec![0u8; data.len() + 16];
    let n = gp::encode(&mut data, bracketed, &mut buf).expect("ghostty paste encode");
    buf.truncate(n);
    buf
}

#[test]
fn paste_matches_ghostty() {
    // Every byte alone and in context, then random data.
    let mut cases: Vec<Vec<u8>> = vec![
        b"".to_vec(),
        b"hello".to_vec(),
        b"a\x1b[201~b".to_vec(),
        b"\x1b[200~x\x1b[201~".to_vec(),
        b"one\r\ntwo\nthree\r".to_vec(),
        "naïve 😀\n".as_bytes().to_vec(),
    ];
    for b in 0..=255u8 {
        cases.push(vec![b]);
        cases.push(vec![b'x', b, b'\n', b, b'y']);
    }
    let mut rng = Rng(0xdead_beef_cafe_f00d);
    for _ in 0..20_000 {
        let len = rng.below(40);
        let alphabet = b"ab \r\n\t\x1b[201~\x00\x03\x7f\x15\x1c\xc3\xa9";
        cases.push((0..len).map(|_| *rng.pick(alphabet)).collect());
    }
    for data in &cases {
        for bracketed in [false, true] {
            let mut k = Vec::new();
            encode_paste(data, PasteOptions { bracketed }, &mut k);
            assert_eq!(
                escape(&k),
                escape(&ghostty_paste(data, bracketed)),
                "paste {:?} bracketed {bracketed}",
                escape(data)
            );
        }
        assert_eq!(
            is_safe_paste(data),
            gp::is_safe(data),
            "is_safe {:?}",
            escape(data)
        );
    }
}

/// `is_safe_paste_with` against Ghostty's terminal paste, which refuses
/// what is unsafe for its mode unless allowed.
#[test]
fn is_safe_with_matches_ghostty_terminal_paste() {
    let cases: [&[u8]; 8] = [
        b"hello",
        b"hello\nworld",
        b"hello\rworld",
        b"he\x1b[201~llo",
        b"\n",
        b"tab\there",
        b"x\x1b[200~y",
        b"\r\n\x1b[201~",
    ];
    for bracketed in [false, true] {
        for data in cases {
            let mut g = GhosttyTerminal::new(20, 5, 0);
            if bracketed {
                g.feed(b"\x1b[?2004h");
            }
            let result = g.paste_text(data);
            let ghostty_safe = !matches!(result, Err(libghostty_vt::Error::Rejected));
            assert_eq!(
                is_safe_paste_with(data, PasteOptions { bracketed }),
                ghostty_safe,
                "{:?} bracketed {bracketed}",
                escape(data)
            );
            // What Ghostty wrote is the encoding.
            if ghostty_safe {
                let mut k = Vec::new();
                encode_paste(data, PasteOptions { bracketed }, &mut k);
                assert_eq!(escape(&g.take_pty_output()), escape(&k));
            }
        }
    }
}

#[test]
fn focus_matches_ghostty() {
    for (focused, ev) in [(true, gf::Event::Gained), (false, gf::Event::Lost)] {
        let mut buf = [0u8; 8];
        let n = ev.encode(&mut buf).expect("focus encode");
        let mut t = Terminal::new(10, 5, Config::default());
        t.feed(b"\x1b[?1004h");
        let mut out = Vec::new();
        encode_focus(focused, t.modes(), &mut out);
        assert_eq!(out, &buf[..n]);
    }
}

// Terminal state: the options each terminal gives its encoders.

/// Sequences that change what the encoders read.
const STATE_SEQUENCES: &[&[u8]] = &[
    b"\x1b[?1h",
    b"\x1b[?1l",
    b"\x1b=",
    b"\x1b>",
    b"\x1b[?66h",
    b"\x1b[?66l",
    b"\x1b[?67h",
    b"\x1b[?67l",
    b"\x1b[?1035h",
    b"\x1b[?1035l",
    b"\x1b[?1036h",
    b"\x1b[?1036l",
    b"\x1b[>4;2m",
    b"\x1b[>4;1m",
    b"\x1b[>4m",
    b"\x1b[>m",
    b"\x1b[>1m",
    b"\x1b[>5;2m",
    b"\x1b[>4;2;1m",
    b"\x1b[>4n",
    b"\x1b[>n",
    b"\x1b[>1u",
    b"\x1b[>3u",
    b"\x1b[>31u",
    b"\x1b[>32u",
    b"\x1b[>u",
    b"\x1b[>1;2u",
    b"\x1b[<u",
    b"\x1b[<2u",
    b"\x1b[<9u",
    b"\x1b[<0u",
    b"\x1b[=5u",
    b"\x1b[=2;2u",
    b"\x1b[=1;3u",
    b"\x1b[=u",
    b"\x1b[=4;4u",
    b"\x1b[=40u",
    b"\x1b[?9h",
    b"\x1b[?9l",
    b"\x1b[?1000h",
    b"\x1b[?1000l",
    b"\x1b[?1002h",
    b"\x1b[?1002l",
    b"\x1b[?1003h",
    b"\x1b[?1003l",
    b"\x1b[?1005h",
    b"\x1b[?1005l",
    b"\x1b[?1006h",
    b"\x1b[?1006l",
    b"\x1b[?1015h",
    b"\x1b[?1015l",
    b"\x1b[?1016h",
    b"\x1b[?1016l",
    b"\x1b[?1000;1006s",
    b"\x1b[?1000;1006r",
    b"\x1b[?1h\x1b[?1s",
    b"\x1b[?1r",
    b"\x1b[?1049h",
    b"\x1b[?1049l",
    b"\x1b[?47h",
    b"\x1b[?47l",
    b"\x1b[?1047h",
    b"\x1b[?1047l",
    b"\x1b[!p",
    b"\x1bc",
    b"\x1b[?2004h",
    b"\x1b[?2004l",
    b"\x1b[?1004h",
    b"hello",
];

/// The key events used to compare encoder configurations: one per area
/// of the encoding the options change.
fn probe_events() -> Vec<KeyEvent<'static>> {
    let ev = |key, mods, text: &'static str, unshifted| KeyEvent {
        key,
        mods,
        text,
        unshifted,
        ..KeyEvent::default()
    };
    vec![
        ev(Key::ArrowUp, Mods::empty(), "", None),
        ev(Key::Numpad1, Mods::empty(), "1", Some('1')),
        ev(Key::Numpad1, Mods::NUM_LOCK, "1", Some('1')),
        ev(Key::Backspace, Mods::empty(), "", None),
        ev(Key::KeyA, Mods::ALT, "a", Some('a')),
        ev(Key::KeyA, Mods::CTRL, "a", Some('a')),
        ev(Key::KeyA, Mods::SHIFT | Mods::CTRL, "A", Some('a')),
        ev(Key::Enter, Mods::SHIFT, "", None),
        ev(Key::KeyJ, Mods::SHIFT, "J", Some('j')),
        KeyEvent {
            action: KeyAction::Release,
            ..ev(Key::KeyA, Mods::empty(), "a", Some('a'))
        },
        ev(Key::ShiftLeft, Mods::SHIFT, "", None),
    ]
}

fn mouse_probes() -> Vec<MouseEvent> {
    let mut out = Vec::new();
    for action in MOUSE_ACTIONS {
        for button in [None, Some(MouseButton::Left), Some(MouseButton::Right)] {
            out.push(MouseEvent {
                action,
                button,
                mods: Mods::SHIFT,
                x: 250.0,
                y: 7.5,
            });
        }
    }
    out
}

#[test]
fn terminal_state_gives_ghostty_s_encoder_options() {
    let mut rng = Rng(0x0123_4567_89ab_cdef);
    let size = MouseSize {
        screen_width: 1000,
        screen_height: 500,
        cell_width: 2,
        cell_height: 4,
        ..MouseSize::default()
    };
    for run in 0..300 {
        let mut k = Terminal::new(40, 10, Config::default());
        let mut g = GhosttyTerminal::new(40, 10, 0);
        let mut fed = Vec::new();
        for _ in 0..rng.below(30) + 1 {
            let seq = *rng.pick(STATE_SEQUENCES);
            fed.extend_from_slice(seq);
            k.feed(seq);
            g.feed(seq);
            // The kitty query reply, now.
            k.feed(b"\x1b[?u");
            g.feed(b"\x1b[?u");
            assert_eq!(
                escape(&k.take_pty_output()),
                escape(&g.take_pty_output()),
                "run {run} after {}",
                escape(&fed)
            );

            let gt = g.terminal();
            let flags = gt.kitty_keyboard_flags().expect("kitty flags");
            assert_eq!(
                k.kitty_flags().bits(),
                flags.bits(),
                "run {run} after {}",
                escape(&fed)
            );
            // Ghostty's `is_mouse_tracking` reads the four modes; the
            // tracking mode in effect is compared through the encoders below.
            let any_mode = [
                Mode::MouseEventX10,
                Mode::MouseEventNormal,
                Mode::MouseEventButton,
                Mode::MouseEventAny,
            ]
            .into_iter()
            .any(|m| k.modes().get(m));
            assert_eq!(
                any_mode,
                gt.is_mouse_tracking().expect("mouse tracking"),
                "run {run} after {}",
                escape(&fed)
            );

            // Keys through the encoders configured from each terminal.
            let mut genc = gk::Encoder::new().expect("key encoder");
            genc.set_options_from_terminal(gt);
            let mut gev = gk::Event::new().expect("key event");
            let opts = k.key_options();
            for e in probe_events() {
                gev.set_action(match e.action {
                    KeyAction::Press => gk::Action::Press,
                    KeyAction::Repeat => gk::Action::Repeat,
                    KeyAction::Release => gk::Action::Release,
                })
                .set_key(gk::Key::try_from(e.key as i32).expect("key"))
                .set_mods(gk::Mods::from_bits_retain(e.mods.bits()))
                .set_utf8(if e.text.is_empty() {
                    None
                } else {
                    Some(e.text)
                })
                .set_unshifted_codepoint(e.unshifted.unwrap_or('\0'));
                let mut gb = Vec::new();
                genc.encode_to_vec(&gev, &mut gb).expect("encode");
                assert_eq!(
                    escape(&kimbo_key(&e, &opts)),
                    escape(&gb),
                    "run {run} {:?} {:?} after {}",
                    e.key,
                    e.mods,
                    escape(&fed)
                );
            }

            // Mouse through the encoders configured from each terminal.
            let mut menc = gm::Encoder::new().expect("mouse encoder");
            menc.set_options_from_terminal(gt);
            menc.set_size(gm::EncoderSize {
                screen_width: size.screen_width,
                screen_height: size.screen_height,
                cell_width: size.cell_width,
                cell_height: size.cell_height,
                ..gm::EncoderSize::default()
            })
            .expect("size");
            let mut mev = gm::Event::new().expect("mouse event");
            let mo = MouseOptions {
                tracking: k.mouse_tracking(),
                format: k.mouse_format(),
                size,
                any_button_pressed: false,
            };
            for e in mouse_probes() {
                mev.set_action(match e.action {
                    MouseAction::Press => gm::Action::Press,
                    MouseAction::Release => gm::Action::Release,
                    MouseAction::Motion => gm::Action::Motion,
                })
                .set_button(e.button.map(button))
                .set_mods(gk::Mods::from_bits_retain(e.mods.bits()))
                .set_position(gm::Position { x: e.x, y: e.y });
                let mut gb = Vec::new();
                menc.encode_to_vec(&mev, &mut gb).expect("encode");
                let mut kb = Vec::new();
                encode_mouse(&e, &mo, None, &mut kb);
                assert_eq!(
                    escape(&kb),
                    escape(&gb),
                    "run {run} {e:?} after {}",
                    escape(&fed)
                );
            }
        }
    }
}

/// Push 1, push 3, pop: flags 1, and the `CSI ? u` reply is Ghostty's.
#[test]
fn kitty_flag_stack_round_trip() {
    vt_reference::differential_reply(
        "kitty_flag_stack_round_trip",
        80,
        24,
        b"\x1b[>1u\x1b[>3u\x1b[<u\x1b[?u",
    );
    let mut g = GhosttyTerminal::new(80, 24, 0);
    g.feed(b"\x1b[>1u\x1b[>3u\x1b[<u\x1b[?u");
    assert_eq!(g.take_pty_output(), b"\x1b[?1u");
}
