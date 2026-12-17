//! The token vocabulary: keys, the filled-in `Tokens` struct, bases.

use super::color::Color;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Base {
    Dark,
    Light,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum TokenKey {
    Bg,
    Chrome,
    Surface,
    Raised,
    Hover,
    Active,
    Line,
    LineStrong,
    Fg,
    Fg2,
    Fg3,
    Accent,
    OnAccent,
    Match,
    MatchCurrent,
    OnMatchCurrent,
    Scrim,
    Shadow,
    Cursor,
    Selection,
    Tab,
    TabFg,
    TabFg2,
    Border,
    Black,
    Red,
    Green,
    Yellow,
    Blue,
    Magenta,
    Cyan,
    White,
    BrightBlack,
    BrightRed,
    BrightGreen,
    BrightYellow,
    BrightBlue,
    BrightMagenta,
    BrightCyan,
    BrightWhite,
}

use TokenKey::*;

impl TokenKey {
    /// The 16 non-ANSI table tokens (bg through scrim), then cursor,
    /// on-match-current, shadow, selection, then the four chrome tokens
    /// (tab, tab-fg, tab-fg-2, border), then ANSI 0 to 15.
    pub const ALL: [TokenKey; 40] = [
        Bg,
        Chrome,
        Surface,
        Raised,
        Hover,
        Active,
        Line,
        LineStrong,
        Fg,
        Fg2,
        Fg3,
        Accent,
        OnAccent,
        Match,
        MatchCurrent,
        Scrim,
        Cursor,
        OnMatchCurrent,
        Shadow,
        Selection,
        Tab,
        TabFg,
        TabFg2,
        Border,
        Black,
        Red,
        Green,
        Yellow,
        Blue,
        Magenta,
        Cyan,
        White,
        BrightBlack,
        BrightRed,
        BrightGreen,
        BrightYellow,
        BrightBlue,
        BrightMagenta,
        BrightCyan,
        BrightWhite,
    ];

    pub fn json_key(self) -> &'static str {
        match self {
            Bg => "bg",
            Chrome => "chrome",
            Surface => "surface",
            Raised => "raised",
            Hover => "hover",
            Active => "active",
            Line => "line",
            LineStrong => "line-strong",
            Fg => "fg",
            Fg2 => "fg-2",
            Fg3 => "fg-3",
            Accent => "accent",
            OnAccent => "on-accent",
            Match => "match",
            MatchCurrent => "match-current",
            OnMatchCurrent => "on-match-current",
            Scrim => "scrim",
            Shadow => "shadow",
            Cursor => "cursor",
            Selection => "selection",
            Tab => "tab",
            TabFg => "tab-fg",
            TabFg2 => "tab-fg-2",
            Border => "border",
            Black => "black",
            Red => "red",
            Green => "green",
            Yellow => "yellow",
            Blue => "blue",
            Magenta => "magenta",
            Cyan => "cyan",
            White => "white",
            BrightBlack => "bright-black",
            BrightRed => "bright-red",
            BrightGreen => "bright-green",
            BrightYellow => "bright-yellow",
            BrightBlue => "bright-blue",
            BrightMagenta => "bright-magenta",
            BrightCyan => "bright-cyan",
            BrightWhite => "bright-white",
        }
    }

    pub fn from_json_key(s: &str) -> Option<TokenKey> {
        TokenKey::ALL.into_iter().find(|k| k.json_key() == s)
    }

    /// 0 to 15 for the ANSI tokens, `None` for the rest.
    pub fn ansi_index(self) -> Option<usize> {
        match self {
            Black => Some(0),
            Red => Some(1),
            Green => Some(2),
            Yellow => Some(3),
            Blue => Some(4),
            Magenta => Some(5),
            Cyan => Some(6),
            White => Some(7),
            BrightBlack => Some(8),
            BrightRed => Some(9),
            BrightGreen => Some(10),
            BrightYellow => Some(11),
            BrightBlue => Some(12),
            BrightMagenta => Some(13),
            BrightCyan => Some(14),
            BrightWhite => Some(15),
            _ => None,
        }
    }
}

/// Every token, always filled. "fg-2" is `fg_2`; "match" is a keyword, hence
/// `find_match`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tokens {
    pub bg: Color,
    pub chrome: Color,
    pub surface: Color,
    pub raised: Color,
    pub hover: Color,
    pub active: Color,
    pub line: Color,
    pub line_strong: Color,
    pub fg: Color,
    pub fg_2: Color,
    pub fg_3: Color,
    pub accent: Color,
    pub on_accent: Color,
    pub find_match: Color,
    pub find_match_current: Color,
    pub on_find_match_current: Color,
    pub scrim: Color,
    pub shadow: Color,
    pub cursor: Color,
    pub selection: Color,
    /// The active tab's fill.
    pub tab: Color,
    /// The active tab's name.
    pub tab_fg: Color,
    /// The other tabs' names.
    pub tab_fg_2: Color,
    /// Chrome hairlines, pane dividers and the active tab's outline.
    pub border: Color,
    /// ANSI 0 to 15: black red green yellow blue magenta cyan white, then bright.
    pub ansi: [Color; 16],
}

impl Tokens {
    /// Build a full set by asking for every key.
    pub fn from_fn(mut f: impl FnMut(TokenKey) -> Color) -> Tokens {
        let z = Color::opaque(0, 0, 0);
        let mut t = Tokens {
            bg: z,
            chrome: z,
            surface: z,
            raised: z,
            hover: z,
            active: z,
            line: z,
            line_strong: z,
            fg: z,
            fg_2: z,
            fg_3: z,
            accent: z,
            on_accent: z,
            find_match: z,
            find_match_current: z,
            on_find_match_current: z,
            scrim: z,
            shadow: z,
            cursor: z,
            selection: z,
            tab: z,
            tab_fg: z,
            tab_fg_2: z,
            border: z,
            ansi: [z; 16],
        };
        for k in TokenKey::ALL {
            t.set(k, f(k));
        }
        t
    }

    pub fn get(&self, key: TokenKey) -> Color {
        if let Some(i) = key.ansi_index() {
            return self.ansi[i];
        }
        match key {
            Bg => self.bg,
            Chrome => self.chrome,
            Surface => self.surface,
            Raised => self.raised,
            Hover => self.hover,
            Active => self.active,
            Line => self.line,
            LineStrong => self.line_strong,
            Fg => self.fg,
            Fg2 => self.fg_2,
            Fg3 => self.fg_3,
            Accent => self.accent,
            OnAccent => self.on_accent,
            Match => self.find_match,
            MatchCurrent => self.find_match_current,
            OnMatchCurrent => self.on_find_match_current,
            Scrim => self.scrim,
            Shadow => self.shadow,
            Cursor => self.cursor,
            Selection => self.selection,
            Tab => self.tab,
            TabFg => self.tab_fg,
            TabFg2 => self.tab_fg_2,
            Border => self.border,
            _ => unreachable!("ansi keys handled above"),
        }
    }

    pub fn set(&mut self, key: TokenKey, c: Color) {
        if let Some(i) = key.ansi_index() {
            self.ansi[i] = c;
            return;
        }
        let slot = match key {
            Bg => &mut self.bg,
            Chrome => &mut self.chrome,
            Surface => &mut self.surface,
            Raised => &mut self.raised,
            Hover => &mut self.hover,
            Active => &mut self.active,
            Line => &mut self.line,
            LineStrong => &mut self.line_strong,
            Fg => &mut self.fg,
            Fg2 => &mut self.fg_2,
            Fg3 => &mut self.fg_3,
            Accent => &mut self.accent,
            OnAccent => &mut self.on_accent,
            Match => &mut self.find_match,
            MatchCurrent => &mut self.find_match_current,
            OnMatchCurrent => &mut self.on_find_match_current,
            Scrim => &mut self.scrim,
            Shadow => &mut self.shadow,
            Cursor => &mut self.cursor,
            Selection => &mut self.selection,
            Tab => &mut self.tab,
            TabFg => &mut self.tab_fg,
            TabFg2 => &mut self.tab_fg_2,
            Border => &mut self.border,
            _ => unreachable!("ansi keys handled above"),
        };
        *slot = c;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_is_every_key_once_and_json_keys_round_trip() {
        assert_eq!(TokenKey::ALL.len(), 40);
        let mut seen = std::collections::BTreeSet::new();
        for k in TokenKey::ALL {
            assert!(seen.insert(k), "{k:?} twice");
            assert_eq!(TokenKey::from_json_key(k.json_key()), Some(k));
        }
        assert_eq!(TokenKey::from_json_key("glow"), None);
    }

    #[test]
    fn all_order_follows_the_ruling() {
        let keys: Vec<_> = TokenKey::ALL.iter().map(|k| k.json_key()).collect();
        assert_eq!(keys[15], "scrim");
        assert_eq!(
            &keys[16..20],
            ["cursor", "on-match-current", "shadow", "selection"]
        );
        assert_eq!(&keys[20..24], ["tab", "tab-fg", "tab-fg-2", "border"]);
        assert_eq!(keys[24], "black");
        assert_eq!(keys[39], "bright-white");
        for (i, k) in TokenKey::ALL[24..].iter().enumerate() {
            assert_eq!(k.ansi_index(), Some(i));
        }
        assert!(TokenKey::ALL[..24].iter().all(|k| k.ansi_index().is_none()));
    }

    #[test]
    fn get_and_set_agree_for_every_key() {
        let mut t = Tokens::from_fn(|_| Color::opaque(0, 0, 0));
        for (i, k) in TokenKey::ALL.into_iter().enumerate() {
            t.set(k, Color::opaque(i as u8, 1, 2));
        }
        for (i, k) in TokenKey::ALL.into_iter().enumerate() {
            assert_eq!(t.get(k), Color::opaque(i as u8, 1, 2), "{k:?}");
        }
    }
}
