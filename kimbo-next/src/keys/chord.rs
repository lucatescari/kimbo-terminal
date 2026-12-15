//! A keyboard shortcut: modifiers plus one key, in the spelling of
//! today's keybindings (`cmd-shift-d`, `cmd-]`, `cmd-up`).

use gpui::Keystroke;

/// Key names gpui gives a bare modifier press.
const MODIFIER_KEYS: [&str; 5] = ["shift", "control", "alt", "platform", "function"];

/// Words a chord string may use for modifiers.
const MODIFIER_WORDS: [&str; 4] = ["cmd", "ctrl", "alt", "shift"];

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Chord {
    pub cmd: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub key: String,
}

impl Chord {
    /// Parses `cmd-shift-d` in any modifier order and case. `None` for an
    /// empty key, a modifier as the key, an unknown token, or a key that
    /// contains `-` (which also rules out `cmd--`).
    pub fn parse(s: &str) -> Option<Chord> {
        let lower = s.to_ascii_lowercase();
        let mut tokens: Vec<&str> = lower.split('-').collect();
        let key = tokens.pop()?;
        if key.is_empty() || MODIFIER_WORDS.contains(&key) {
            return None;
        }
        let mut chord = Chord {
            cmd: false,
            ctrl: false,
            alt: false,
            shift: false,
            key: key.to_string(),
        };
        for token in tokens {
            match token {
                "cmd" => chord.cmd = true,
                "ctrl" => chord.ctrl = true,
                "alt" => chord.alt = true,
                "shift" => chord.shift = true,
                _ => return None,
            }
        }
        Some(chord)
    }

    /// `cmd-ctrl-alt-shift-key`, in that order. Also the keystroke string
    /// handed to gpui's `KeyBinding::new`.
    pub fn canonical(&self) -> String {
        let mut out = String::new();
        for (on, word) in [
            (self.cmd, "cmd"),
            (self.ctrl, "ctrl"),
            (self.alt, "alt"),
            (self.shift, "shift"),
        ] {
            if on {
                out.push_str(word);
                out.push('-');
            }
        }
        out.push_str(&self.key);
        out
    }

    /// Only chords with ⌘ can be bound, as today.
    pub fn is_bindable(&self) -> bool {
        self.cmd && !self.key.is_empty() && !MODIFIER_WORDS.contains(&self.key.as_str())
    }

    /// `["⌘", "⇧", "D"]` for `cmd-shift-d`.
    pub fn display_parts(&self) -> Vec<String> {
        let mut parts = Vec::new();
        for (on, sym) in [
            (self.cmd, "⌘"),
            (self.ctrl, "⌃"),
            (self.alt, "⌥"),
            (self.shift, "⇧"),
        ] {
            if on {
                parts.push(sym.to_string());
            }
        }
        parts.push(match self.key.as_str() {
            "up" => "↑".to_string(),
            "down" => "↓".to_string(),
            "left" => "←".to_string(),
            "right" => "→".to_string(),
            k if k.chars().count() == 1 => k.to_uppercase(),
            k => k.to_string(),
        });
        parts
    }

    /// The parts joined, `⌘⇧D`.
    pub fn display(&self) -> String {
        self.display_parts().concat()
    }

    /// `None` unless ⌘ is held with a non-modifier key. `ks.key` is gpui's
    /// binding key name, so the chord round-trips through `KeyBinding`. A
    /// `-` key is refused too: [`Chord::parse`] cannot read it back.
    pub fn from_keystroke(ks: &Keystroke) -> Option<Chord> {
        if !ks.modifiers.platform {
            return None;
        }
        let key = ks.key.as_str();
        if key.is_empty() || key.contains('-') || MODIFIER_KEYS.contains(&key) {
            return None;
        }
        Some(Chord {
            cmd: true,
            ctrl: ks.modifiers.control,
            alt: ks.modifiers.alt,
            shift: ks.modifiers.shift,
            key: key.to_string(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::registry::ACTIONS;
    use gpui::Keystroke;

    #[test]
    fn parse_canonicalises() {
        assert_eq!(
            Chord::parse("shift-CMD-D").unwrap().canonical(),
            "cmd-shift-d"
        );
        for s in ["cmd-]", "cmd-,", "cmd-up"] {
            assert_eq!(Chord::parse(s).unwrap().canonical(), s);
        }
        for s in ["", "cmd", "cmd-shift", "cmd--", "hyper-k"] {
            assert_eq!(Chord::parse(s), None, "{s:?}");
        }
    }

    #[test]
    fn bindable_needs_cmd() {
        assert!(!Chord::parse("ctrl-k").unwrap().is_bindable());
        assert!(Chord::parse("cmd-k").unwrap().is_bindable());
    }

    #[test]
    fn display_matches_today() {
        let c = Chord::parse("cmd-shift-d").unwrap();
        assert_eq!(c.display_parts(), ["⌘", "⇧", "D"]);
        assert_eq!(c.display(), "⌘⇧D");
        assert_eq!(Chord::parse("cmd-,").unwrap().display_parts(), ["⌘", ","]);
        assert_eq!(Chord::parse("cmd-up").unwrap().display_parts(), ["⌘", "↑"]);
        assert_eq!(
            Chord::parse("cmd-ctrl-alt-shift-x")
                .unwrap()
                .display_parts(),
            ["⌘", "⌃", "⌥", "⇧", "X"]
        );
        assert_eq!(Chord::parse("cmd-]").unwrap().display_parts(), ["⌘", "]"]);
    }

    #[test]
    fn from_keystroke_needs_cmd_and_a_key() {
        let ks = Keystroke::parse("cmd-alt-k").unwrap();
        assert_eq!(Chord::from_keystroke(&ks).unwrap().canonical(), "cmd-alt-k");
        assert_eq!(
            Chord::from_keystroke(&Keystroke::parse("ctrl-k").unwrap()),
            None
        );
        let bare = Keystroke {
            key: "shift".into(),
            ..Default::default()
        };
        assert_eq!(Chord::from_keystroke(&bare), None);
        let cmd_shift = Keystroke::parse("cmd-shift").unwrap();
        assert_eq!(Chord::from_keystroke(&cmd_shift), None);
    }

    #[test]
    fn registry_defaults_round_trip_through_keystrokes() {
        for c in ACTIONS {
            let chord = Chord::parse(c.default_chord).unwrap();
            let ks =
                Keystroke::parse_with_os(&chord.canonical(), gpui::OperatingSystem::Mac).unwrap();
            assert_eq!(Chord::from_keystroke(&ks), Some(chord), "{}", c.id);
        }
    }
}
