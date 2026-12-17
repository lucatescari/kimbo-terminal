// Ported from Ghostty (MIT), src/terminal/kitty/key.zig, src/input/kitty.zig
// and the kitty part of src/input/key_encode.zig at vt-1.0.2.

//! The kitty keyboard protocol: its flags, the per-screen flag stack that
//! `CSI > u`, `CSI < u` and `CSI = u` change, the table of functional keys
//! and the `CSI ... u` sequence.

use super::key::{Key, KeyAction, Mods};
use super::{is_control, push_decimal};

bitflags::bitflags! {
    /// The kitty keyboard protocol's progressive enhancement flags. Empty
    /// means the protocol is off and keys use the legacy encoding.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
    pub struct KittyFlags: u8 {
        /// 1: disambiguate escape codes.
        const DISAMBIGUATE = 1;
        /// 2: report press, repeat and release.
        const REPORT_EVENTS = 2;
        /// 4: report the shifted and base layout keys.
        const REPORT_ALTERNATES = 4;
        /// 8: report every key as an escape code, Enter, Tab and Backspace
        /// included.
        const REPORT_ALL = 8;
        /// 16: report the text a key produces.
        const REPORT_ASSOCIATED = 16;
    }
}

/// How `CSI = flags ; mode u` combines the flags with the current ones.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KittySetMode {
    /// 1: replace.
    Set,
    /// 2: add.
    Or,
    /// 3: remove.
    Not,
}

/// The flag stack of one screen (Ghostty's `FlagStack`): eight entries in
/// a ring, so a push onto a full stack evicts the oldest and popping more
/// than was pushed wraps around.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct KittyFlagStack {
    flags: [KittyFlags; 8],
    idx: u8,
}

impl KittyFlagStack {
    /// The flags in effect.
    pub(crate) fn current(&self) -> KittyFlags {
        self.flags[usize::from(self.idx)]
    }

    /// `CSI = flags ; mode u`.
    pub(crate) fn set(&mut self, mode: KittySetMode, flags: KittyFlags) {
        let current = &mut self.flags[usize::from(self.idx)];
        *current = match mode {
            KittySetMode::Set => flags,
            KittySetMode::Or => *current | flags,
            KittySetMode::Not => *current - flags,
        };
    }

    /// `CSI > flags u`. A full stack evicts its oldest entry.
    pub(crate) fn push(&mut self, flags: KittyFlags) {
        self.idx = (self.idx + 1) % 8;
        self.flags[usize::from(self.idx)] = flags;
    }

    /// `CSI < n u`. Popping eight or more clears the stack (Ghostty's
    /// guard against a huge count); fewer wrap around past the bottom.
    pub(crate) fn pop(&mut self, n: usize) {
        if n >= self.flags.len() {
            *self = KittyFlagStack::default();
            return;
        }
        for _ in 0..n {
            self.flags[usize::from(self.idx)] = KittyFlags::empty();
            self.idx = (self.idx + 7) % 8;
        }
    }
}

/// One functional key of the protocol: its key number, the final byte of
/// its sequence and whether it is a modifier key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Entry {
    pub(super) key: Key,
    pub(super) code: u32,
    pub(super) final_byte: u8,
    pub(super) modifier: bool,
}

/// The functional keys, from the kitty specification (Ghostty's table,
/// itself ported from foot).
pub(super) const ENTRIES: &[Entry] = &[
    e(Key::Escape, 27, b'u', false),
    e(Key::Enter, 13, b'u', false),
    e(Key::Tab, 9, b'u', false),
    e(Key::Backspace, 127, b'u', false),
    e(Key::Insert, 2, b'~', false),
    e(Key::Delete, 3, b'~', false),
    e(Key::ArrowLeft, 1, b'D', false),
    e(Key::ArrowRight, 1, b'C', false),
    e(Key::ArrowUp, 1, b'A', false),
    e(Key::ArrowDown, 1, b'B', false),
    e(Key::PageUp, 5, b'~', false),
    e(Key::PageDown, 6, b'~', false),
    e(Key::Home, 1, b'H', false),
    e(Key::End, 1, b'F', false),
    e(Key::CapsLock, 57358, b'u', true),
    e(Key::ScrollLock, 57359, b'u', false),
    e(Key::NumLock, 57360, b'u', true),
    e(Key::PrintScreen, 57361, b'u', false),
    e(Key::Pause, 57362, b'u', false),
    e(Key::F1, 1, b'P', false),
    e(Key::F2, 1, b'Q', false),
    e(Key::F3, 13, b'~', false),
    e(Key::F4, 1, b'S', false),
    e(Key::F5, 15, b'~', false),
    e(Key::F6, 17, b'~', false),
    e(Key::F7, 18, b'~', false),
    e(Key::F8, 19, b'~', false),
    e(Key::F9, 20, b'~', false),
    e(Key::F10, 21, b'~', false),
    e(Key::F11, 23, b'~', false),
    e(Key::F12, 24, b'~', false),
    e(Key::F13, 57376, b'u', false),
    e(Key::F14, 57377, b'u', false),
    e(Key::F15, 57378, b'u', false),
    e(Key::F16, 57379, b'u', false),
    e(Key::F17, 57380, b'u', false),
    e(Key::F18, 57381, b'u', false),
    e(Key::F19, 57382, b'u', false),
    e(Key::F20, 57383, b'u', false),
    e(Key::F21, 57384, b'u', false),
    e(Key::F22, 57385, b'u', false),
    e(Key::F23, 57386, b'u', false),
    e(Key::F24, 57387, b'u', false),
    e(Key::F25, 57388, b'u', false),
    e(Key::Numpad0, 57399, b'u', false),
    e(Key::Numpad1, 57400, b'u', false),
    e(Key::Numpad2, 57401, b'u', false),
    e(Key::Numpad3, 57402, b'u', false),
    e(Key::Numpad4, 57403, b'u', false),
    e(Key::Numpad5, 57404, b'u', false),
    e(Key::Numpad6, 57405, b'u', false),
    e(Key::Numpad7, 57406, b'u', false),
    e(Key::Numpad8, 57407, b'u', false),
    e(Key::Numpad9, 57408, b'u', false),
    e(Key::NumpadDecimal, 57409, b'u', false),
    e(Key::NumpadDivide, 57410, b'u', false),
    e(Key::NumpadMultiply, 57411, b'u', false),
    e(Key::NumpadSubtract, 57412, b'u', false),
    e(Key::NumpadAdd, 57413, b'u', false),
    e(Key::NumpadEnter, 57414, b'u', false),
    e(Key::NumpadEqual, 57415, b'u', false),
    e(Key::NumpadSeparator, 57416, b'u', false),
    e(Key::NumpadLeft, 57417, b'u', false),
    e(Key::NumpadRight, 57418, b'u', false),
    e(Key::NumpadUp, 57419, b'u', false),
    e(Key::NumpadDown, 57420, b'u', false),
    e(Key::NumpadPageUp, 57421, b'u', false),
    e(Key::NumpadPageDown, 57422, b'u', false),
    e(Key::NumpadHome, 57423, b'u', false),
    e(Key::NumpadEnd, 57424, b'u', false),
    e(Key::NumpadInsert, 57425, b'u', false),
    e(Key::NumpadDelete, 57426, b'u', false),
    e(Key::NumpadBegin, 57427, b'u', false),
    e(Key::ShiftLeft, 57441, b'u', true),
    e(Key::ShiftRight, 57447, b'u', true),
    e(Key::ControlLeft, 57442, b'u', true),
    e(Key::ControlRight, 57448, b'u', true),
    e(Key::MetaLeft, 57444, b'u', true),
    e(Key::MetaRight, 57450, b'u', true),
    e(Key::AltLeft, 57443, b'u', true),
    e(Key::AltRight, 57449, b'u', true),
];

const fn e(key: Key, code: u32, final_byte: u8, modifier: bool) -> Entry {
    Entry {
        key,
        code,
        final_byte,
        modifier,
    }
}

/// The table entry for `key`, if it is a functional key.
pub(super) fn entry(key: Key) -> Option<Entry> {
    ENTRIES.iter().find(|e| e.key == key).copied()
}

/// The event type of a kitty sequence.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum SeqEvent {
    #[default]
    None,
    Press,
    Repeat,
    Release,
}

/// The modifier bits of a kitty sequence.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct KittyMods(pub(super) u8);

impl KittyMods {
    pub(super) const SHIFT: u8 = 1;
    pub(super) const ALT: u8 = 2;
    pub(super) const CTRL: u8 = 4;
    pub(super) const SUPER: u8 = 8;
    pub(super) const HYPER: u8 = 16;
    pub(super) const META: u8 = 32;
    pub(super) const CAPS_LOCK: u8 = 64;
    pub(super) const NUM_LOCK: u8 = 128;

    /// The bits of the input modifiers. Hyper and meta never come from
    /// the input, as in Ghostty.
    pub(super) fn from_input(_action: KeyAction, _key: Key, mods: Mods) -> KittyMods {
        let mut bits = 0;
        for (m, b) in [
            (Mods::SHIFT, Self::SHIFT),
            (Mods::ALT, Self::ALT),
            (Mods::CTRL, Self::CTRL),
            (Mods::SUPER, Self::SUPER),
            (Mods::CAPS_LOCK, Self::CAPS_LOCK),
            (Mods::NUM_LOCK, Self::NUM_LOCK),
        ] {
            if mods.contains(m) {
                bits |= b;
            }
        }
        KittyMods(bits)
    }

    pub(super) fn has(self, bit: u8) -> bool {
        self.0 & bit != 0
    }

    /// The number sent: the bits plus one.
    pub(super) fn seq_int(self) -> u32 {
        u32::from(self.0) + 1
    }

    /// Whether the modifiers keep a key from producing text. Alt counts
    /// only when it acts as Alt (see `OptionAsAlt`).
    pub(super) fn prevents_text(self, alt_prevents_text: bool) -> bool {
        (self.has(Self::ALT) && alt_prevents_text)
            || self.has(Self::CTRL)
            || self.has(Self::SUPER)
            || self.has(Self::HYPER)
            || self.has(Self::META)
    }
}

/// A kitty key sequence:
/// `CSI key:shifted:base ; mods:event ; text u`.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct KittySequence<'a> {
    pub(super) key: u32,
    pub(super) final_byte: u8,
    pub(super) mods: KittyMods,
    pub(super) event: SeqEvent,
    pub(super) alternates: [Option<u32>; 2],
    pub(super) text: &'a str,
}

impl KittySequence<'_> {
    pub(super) fn encode(&self, out: &mut Vec<u8>) {
        if self.final_byte == b'u' || self.final_byte == b'~' {
            self.encode_full(out);
        } else {
            self.encode_special(out);
        }
    }

    /// `CSI key:alternates ; mods:event ; text final`. A press is left out
    /// (kitty omits `:1`), and so is an empty section at the end.
    fn encode_full(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(b"\x1b[");
        push_decimal(out, self.key);
        if let Some(shifted) = self.alternates[0] {
            out.push(b':');
            push_decimal(out, shifted);
        }
        if let Some(base) = self.alternates[1] {
            out.extend_from_slice(if self.alternates[0].is_none() {
                b"::"
            } else {
                b":"
            });
            push_decimal(out, base);
        }

        let mods = self.mods.seq_int();
        let mut emitted = false;
        if self.event != SeqEvent::None && self.event != SeqEvent::Press {
            out.push(b';');
            push_decimal(out, mods);
            out.push(b':');
            push_decimal(out, self.event.code());
            emitted = true;
        } else if mods > 1 {
            out.push(b';');
            push_decimal(out, mods);
            emitted = true;
        }

        let mut count = 0;
        for cp in self.text.chars().map(u32::from) {
            // Control characters are never part of the text.
            if is_control(cp) {
                continue;
            }
            if count == 0 {
                if !emitted {
                    out.push(b';');
                }
                out.push(b';');
            } else {
                out.push(b':');
            }
            push_decimal(out, cp);
            count += 1;
        }
        out.push(self.final_byte);
    }

    /// The legacy-shaped keys (arrows, Home, End, F1, F2, F4):
    /// `CSI 1 ; mods:event final`, or `CSI final` with nothing to say. The
    /// event is written even for a press here, as Ghostty does.
    fn encode_special(&self, out: &mut Vec<u8>) {
        let mods = self.mods.seq_int();
        out.extend_from_slice(b"\x1b[");
        if self.event != SeqEvent::None {
            out.extend_from_slice(b"1;");
            push_decimal(out, mods);
            out.push(b':');
            push_decimal(out, self.event.code());
        } else if mods > 1 {
            out.extend_from_slice(b"1;");
            push_decimal(out, mods);
        }
        out.push(self.final_byte);
    }
}

impl SeqEvent {
    fn code(self) -> u32 {
        match self {
            SeqEvent::None => 0,
            SeqEvent::Press => 1,
            SeqEvent::Repeat => 2,
            SeqEvent::Release => 3,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seq(s: KittySequence<'_>) -> String {
        let mut out = Vec::new();
        s.encode(&mut out);
        String::from_utf8(out).expect("ASCII")
    }

    fn base(key: u32, final_byte: u8) -> KittySequence<'static> {
        KittySequence {
            key,
            final_byte,
            ..KittySequence::default()
        }
    }

    #[test]
    fn kitty_mods_sequence_values() {
        // Ghostty: key_encode.zig "modifier sequence values #2".
        let m = |bits: u8| KittyMods(bits).seq_int();
        assert_eq!(m(0), 1);
        assert_eq!(m(KittyMods::SHIFT), 2);
        assert_eq!(m(KittyMods::ALT), 3);
        assert_eq!(m(KittyMods::CTRL), 5);
        assert_eq!(m(KittyMods::ALT | KittyMods::SHIFT), 4);
        assert_eq!(m(KittyMods::CTRL | KittyMods::SHIFT), 6);
        assert_eq!(m(KittyMods::ALT | KittyMods::CTRL), 7);
        assert_eq!(m(KittyMods::ALT | KittyMods::CTRL | KittyMods::SHIFT), 8);
        assert_eq!(m(0xff), 256);
    }

    #[test]
    fn kitty_mods_from_input() {
        let all = Mods::all();
        let m = KittyMods::from_input(KeyAction::Press, Key::KeyA, all);
        assert_eq!(
            m.0,
            KittyMods::SHIFT
                | KittyMods::ALT
                | KittyMods::CTRL
                | KittyMods::SUPER
                | KittyMods::CAPS_LOCK
                | KittyMods::NUM_LOCK,
            "hyper and meta never come from the input"
        );
        assert!(KittyMods(KittyMods::HYPER).prevents_text(false));
        assert!(KittyMods(KittyMods::META).prevents_text(false));
        assert!(!KittyMods(KittyMods::ALT).prevents_text(false));
        assert!(KittyMods(KittyMods::ALT).prevents_text(true));
        assert!(!KittyMods(KittyMods::SHIFT | KittyMods::CAPS_LOCK).prevents_text(true));
    }

    #[test]
    fn kitty_sequence_backspace() {
        // Ghostty: key_encode.zig "KittySequence: backspace".
        assert_eq!(seq(base(127, b'u')), "\x1b[127u");
        assert_eq!(
            seq(KittySequence {
                event: SeqEvent::Release,
                ..base(127, b'u')
            }),
            "\x1b[127;1:3u"
        );
        assert_eq!(
            seq(KittySequence {
                mods: KittyMods(KittyMods::SHIFT),
                ..base(127, b'u')
            }),
            "\x1b[127;2u"
        );
    }

    #[test]
    fn kitty_sequence_text() {
        // Ghostty: key_encode.zig "KittySequence: text".
        assert_eq!(
            seq(KittySequence {
                text: "A",
                ..base(127, b'u')
            }),
            "\x1b[127;;65u"
        );
        assert_eq!(
            seq(KittySequence {
                event: SeqEvent::Release,
                text: "A",
                ..base(127, b'u')
            }),
            "\x1b[127;1:3;65u"
        );
        assert_eq!(
            seq(KittySequence {
                mods: KittyMods(KittyMods::SHIFT),
                text: "A",
                ..base(127, b'u')
            }),
            "\x1b[127;2;65u"
        );
    }

    #[test]
    fn kitty_sequence_text_with_control_characters() {
        // Ghostty: key_encode.zig "KittySequence: text with control characters".
        assert_eq!(
            seq(KittySequence {
                text: "\n",
                ..base(127, b'u')
            }),
            "\x1b[127u"
        );
        assert_eq!(
            seq(KittySequence {
                text: "A\n",
                ..base(127, b'u')
            }),
            "\x1b[127;;65u"
        );
    }

    #[test]
    fn kitty_sequence_special() {
        // Ghostty: key_encode.zig "KittySequence: special no mods".
        // Ghostty: key_encode.zig "KittySequence: special mods only".
        // Ghostty: key_encode.zig "KittySequence: special mods and event".
        assert_eq!(seq(base(1, b'A')), "\x1b[A");
        assert_eq!(
            seq(KittySequence {
                mods: KittyMods(KittyMods::SHIFT),
                ..base(1, b'A')
            }),
            "\x1b[1;2A"
        );
        assert_eq!(
            seq(KittySequence {
                event: SeqEvent::Release,
                mods: KittyMods(KittyMods::SHIFT),
                ..base(1, b'A')
            }),
            "\x1b[1;2:3A"
        );
        // A press is written out in the special form, unlike `u` and `~`.
        assert_eq!(
            seq(KittySequence {
                event: SeqEvent::Press,
                ..base(1, b'A')
            }),
            "\x1b[1;1:1A"
        );
        assert_eq!(
            seq(KittySequence {
                event: SeqEvent::Press,
                ..base(2, b'~')
            }),
            "\x1b[2~"
        );
    }

    #[test]
    fn kitty_sequence_alternates() {
        assert_eq!(
            seq(KittySequence {
                alternates: [Some(65), None],
                ..base(97, b'u')
            }),
            "\x1b[97:65u"
        );
        assert_eq!(
            seq(KittySequence {
                alternates: [None, Some(59)],
                ..base(1095, b'u')
            }),
            "\x1b[1095::59u"
        );
        assert_eq!(
            seq(KittySequence {
                alternates: [Some(1063), Some(59)],
                ..base(1095, b'u')
            }),
            "\x1b[1095:1063:59u"
        );
    }

    #[test]
    fn flag_stack_ring() {
        // Ghostty's anonymous FlagStack test: the index wraps both ways.
        let mut s = KittyFlagStack::default();
        for n in 1..=8u8 {
            s.push(KittyFlags::from_bits_truncate(n));
        }
        assert_eq!(s.idx, 0, "eight pushes wrap the index to 0");
        assert_eq!(s.current(), KittyFlags::from_bits_truncate(8));
        let mut s = KittyFlagStack::default();
        s.pop(1);
        assert_eq!(s.idx, 7, "popping an empty stack wraps to the top");
        assert_eq!(s.current(), KittyFlags::empty());
    }

    #[test]
    fn entries_cover_ghosttys_table() {
        assert_eq!(ENTRIES.len(), 81, "Ghostty's raw_entries");
        let find = |k: Key| ENTRIES.iter().find(|e| e.key == k).copied();
        let e = find(Key::Escape).expect("escape");
        assert_eq!((e.code, e.final_byte, e.modifier), (27, b'u', false));
        let e = find(Key::F3).expect("f3");
        assert_eq!((e.code, e.final_byte), (13, b'~'));
        let e = find(Key::CapsLock).expect("caps");
        assert_eq!((e.code, e.modifier), (57358, true));
        let e = find(Key::ScrollLock).expect("scroll lock");
        assert_eq!((e.code, e.modifier), (57359, false));
        let e = find(Key::AltRight).expect("right alt");
        assert_eq!((e.code, e.modifier), (57449, true));
        assert!(find(Key::KeyA).is_none());
    }
}
