//! Theme search: the mode chip, name and author words, and colour words.

use gpui::Rgba;
use kimbo_config::look::Base;

use crate::settings::model::ThemePickerMode;

/// Below this saturation (percent) a colour is grey and matches no colour word.
const MIN_SATURATION: f32 = 25.0;

/// What the search looks at for one theme.
pub struct ThemeFacts<'a> {
    pub name: &'a str,
    pub author: Option<&'a str>,
    pub base: Base,
    pub accent: Rgba,
    pub cursor: Rgba,
}

/// The hue test for a colour word: `(hue 0..360, saturation 0..100)`.
/// The saturation gate is part of the test.
pub fn colour_word(word: &str) -> Option<fn(f32, f32) -> bool> {
    fn red(h: f32, s: f32) -> bool {
        s >= MIN_SATURATION && (h >= 345.0 || h <= 15.0)
    }
    fn orange(h: f32, s: f32) -> bool {
        s >= MIN_SATURATION && h > 15.0 && h <= 45.0
    }
    fn yellow(h: f32, s: f32) -> bool {
        s >= MIN_SATURATION && h > 45.0 && h <= 65.0
    }
    fn green(h: f32, s: f32) -> bool {
        s >= MIN_SATURATION && h > 65.0 && h <= 170.0
    }
    fn cyan(h: f32, s: f32) -> bool {
        s >= MIN_SATURATION && h > 170.0 && h <= 200.0
    }
    fn blue(h: f32, s: f32) -> bool {
        s >= MIN_SATURATION && h > 200.0 && h <= 250.0
    }
    fn purple(h: f32, s: f32) -> bool {
        s >= MIN_SATURATION && h > 250.0 && h <= 290.0
    }
    fn pink(h: f32, s: f32) -> bool {
        s >= MIN_SATURATION && h > 290.0 && h < 345.0
    }
    fn warm(h: f32, s: f32) -> bool {
        s >= MIN_SATURATION && (h <= 65.0 || h >= 340.0)
    }
    fn cool(h: f32, s: f32) -> bool {
        s >= MIN_SATURATION && h > 65.0 && h <= 250.0
    }
    Some(match word {
        "red" => red,
        "orange" => orange,
        "yellow" => yellow,
        "green" => green,
        "cyan" => cyan,
        "blue" => blue,
        "purple" => purple,
        "pink" => pink,
        "warm" => warm,
        "cool" => cool,
        _ => return None,
    })
}

/// Hue (0..360) and saturation (0..100) of an HSL conversion.
fn hue_saturation(c: Rgba) -> (f32, f32) {
    let (r, g, b) = (c.r, c.g, c.b);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    if d == 0.0 {
        return (0.0, 0.0);
    }
    let l = (max + min) / 2.0;
    let s = if l > 0.5 {
        d / (2.0 - max - min)
    } else {
        d / (max + min)
    };
    let h = if max == r {
        (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    (h * 60.0, s * 100.0)
}

fn colour_matches(test: fn(f32, f32) -> bool, c: Rgba) -> bool {
    let (h, s) = hue_saturation(c);
    test(h, s)
}

fn token_matches(facts: &ThemeFacts, token: &str) -> bool {
    if facts.name.to_lowercase().contains(token) {
        return true;
    }
    let author = facts
        .author
        .unwrap_or("")
        .trim_start_matches('@')
        .to_lowercase();
    if author.contains(token.trim_start_matches('@')) {
        return true;
    }
    colour_word(token)
        .is_some_and(|t| colour_matches(t, facts.accent) || colour_matches(t, facts.cursor))
}

/// Whether a theme shows for the picker mode and the search text.
pub fn matches(facts: &ThemeFacts, query: &str, mode: ThemePickerMode) -> bool {
    let base_ok = match mode {
        ThemePickerMode::All => true,
        ThemePickerMode::Dark => facts.base == Base::Dark,
        ThemePickerMode::Light => facts.base == Base::Light,
    };
    if !base_ok {
        return false;
    }
    query
        .to_lowercase()
        .split_whitespace()
        .all(|t| token_matches(facts, t))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::rgb;

    fn facts(
        name: &'static str,
        author: Option<&'static str>,
        base: Base,
        accent: u32,
        cursor: u32,
    ) -> ThemeFacts<'static> {
        ThemeFacts {
            name,
            author,
            base,
            accent: rgb(accent),
            cursor: rgb(cursor),
        }
    }

    fn blue() -> ThemeFacts<'static> {
        facts(
            "Kimbo Dark",
            Some("lucatescari"),
            Base::Dark,
            0x569CD6,
            0x569CD6,
        )
    }

    #[test]
    fn mode_filters_base() {
        let light = facts("Paper", None, Base::Light, 0x569CD6, 0x569CD6);
        assert!(!matches(&light, "", ThemePickerMode::Dark));
        assert!(matches(&light, "", ThemePickerMode::All));
        assert!(matches(&light, "", ThemePickerMode::Light));
        assert!(!matches(&blue(), "", ThemePickerMode::Light));
    }

    #[test]
    fn tokens_all_must_match() {
        assert!(matches(&blue(), "kimbo dark", ThemePickerMode::All));
        assert!(matches(&blue(), "  KIMBO   dark ", ThemePickerMode::All));
        assert!(!matches(&blue(), "kimbo nord", ThemePickerMode::All));
    }

    #[test]
    fn author_with_at_sign() {
        assert!(matches(&blue(), "@lucatescari", ThemePickerMode::All));
        assert!(matches(&blue(), "lucatesc", ThemePickerMode::All));
        assert!(!matches(&blue(), "@nobody", ThemePickerMode::All));
        let at = facts("X", Some("@aria"), Base::Dark, 0x808080, 0x808080);
        assert!(matches(&at, "@aria", ThemePickerMode::All));
        assert!(matches(&at, "aria", ThemePickerMode::All));
    }

    #[test]
    fn colour_words_use_accent_or_cursor() {
        // #569CD6 has hue 207.
        let t = facts("Q", None, Base::Dark, 0x569CD6, 0x808080);
        assert!(matches(&t, "blue", ThemePickerMode::All));
        assert!(matches(&t, "cool", ThemePickerMode::All));
        assert!(!matches(&t, "red", ThemePickerMode::All));
        let c = facts("Q", None, Base::Dark, 0x808080, 0xE06C75);
        assert!(matches(&c, "red", ThemePickerMode::All));
        let grey = facts("Q", None, Base::Dark, 0x808080, 0x808080);
        assert!(!matches(&grey, "red", ThemePickerMode::All));
    }

    #[test]
    fn hue_range_edges() {
        let at = |w: &str, h: f32| colour_word(w).unwrap()(h, 100.0);
        assert!(at("red", 15.0) && !at("orange", 15.0));
        assert!(at("orange", 15.5) && !at("red", 15.5));
        assert!(at("red", 345.0) && !at("pink", 345.0));
        assert!(at("pink", 344.9) && !at("red", 344.9));
        assert!(at("yellow", 65.0) && !at("green", 65.0));
        assert!(at("blue", 250.0) && !at("purple", 250.0));
        assert!(at("warm", 340.0) && at("warm", 0.0) && !at("warm", 65.5));
        assert!(!at("cool", 65.0) && at("cool", 250.0));
        assert!(colour_word("greenish").is_none());
        assert!(!colour_word("red").unwrap()(0.0, 24.9));
        assert!(colour_word("red").unwrap()(0.0, 25.0));
    }
}
