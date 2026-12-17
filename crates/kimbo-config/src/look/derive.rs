//! Turning a sparse theme into a full token set.

use std::sync::OnceLock;

use super::color::{contrast, from_oklab, mix, to_oklab, Color, Oklab};
use super::format::{parse, SparseTheme};
use super::tokens::{Base, TokenKey, Tokens};

/// (token, dL, da, db) applied to `bg` in Oklab. Measured from the table, so
/// they reproduce the built-in Kimbo Dark and Kimbo Light exactly.
pub const SURFACE_STEPS_DARK: [(TokenKey, f64, f64, f64); 5] = [
    (TokenKey::Chrome, 0.0180, 0.0, 0.0),
    (TokenKey::Surface, 0.0356, 0.0, 0.0),
    (TokenKey::Raised, 0.0698, 0.0, 0.0),
    (TokenKey::Hover, 0.0864, 0.0, 0.0),
    (TokenKey::Active, 0.1190, 0.0, 0.0),
];
pub const SURFACE_STEPS_LIGHT: [(TokenKey, f64, f64, f64); 5] = [
    (TokenKey::Chrome, -0.0182, -0.0004, 0.0013),
    (TokenKey::Surface, 0.0089, 0.0, 0.0),
    (TokenKey::Raised, -0.0332, -0.0004, 0.0013),
    (TokenKey::Hover, -0.0455, -0.0008, 0.0026),
    (TokenKey::Active, -0.0697, -0.0008, 0.0026),
];

/// (t2, t3): `fg-2` and `fg-3` are `fg` mixed toward `bg` by these amounts.
pub const TEXT_STEPS_DARK: (f64, f64) = (0.300, 0.425);
pub const TEXT_STEPS_LIGHT: (f64, f64) = (0.347, 0.453);

pub(crate) const CONTRAST_MAX: f64 = 4.5;
pub(crate) const CONTRAST_RATIO: f64 = 0.85;
pub(crate) const T3_STEP: f64 = 0.01;
pub(crate) const T3_MIN: f64 = 0.05;

/// Light when the Oklab L of `bg` is at least 0.6, else dark.
pub fn infer_base(bg: Color) -> Base {
    if to_oklab(bg).l >= 0.6 {
        Base::Light
    } else {
        Base::Dark
    }
}

/// The built-in Kimbo Dark or Light, parsed once from the embedded files.
/// They set almost every token; the few left out (tab, tab-fg, tab-fg-2,
/// border) derive from others, so resolving them never asks for a base value.
pub fn base_tokens(base: Base) -> &'static Tokens {
    static DARK: OnceLock<Tokens> = OnceLock::new();
    static LIGHT: OnceLock<Tokens> = OnceLock::new();
    let (cell, bytes) = match base {
        Base::Dark => (&DARK, include_str!("../themes/next/kimbo-dark.json")),
        Base::Light => (&LIGHT, include_str!("../themes/next/kimbo-light.json")),
    };
    cell.get_or_init(|| {
        let sparse = parse(bytes.as_bytes()).expect("embedded built-in theme parses");
        resolve(&sparse)
    })
}

/// Lowers `t3_0` in steps of 0.01 (integer steps, no float accumulation)
/// until `fg` mixed toward `bg` by t3 reaches `target` contrast against `bg`,
/// or t3 is at or below 0.05.
pub(crate) fn lower_t3(fg: Color, bg: Color, t3_0: f64, target: f64) -> f64 {
    let mut k = 0u32;
    loop {
        let t3 = t3_0 - f64::from(k) * T3_STEP;
        if contrast(mix(fg, bg, t3), bg) >= target || t3 <= T3_MIN {
            return t3;
        }
        k += 1;
    }
}

/// Of `bg`, `surface`, `fg` (in that order on a tie) the colour with the
/// highest contrast against `against`.
fn pick_on(against: Color, bg: Color, surface: Color, fg: Color) -> Color {
    let mut best = bg;
    for cand in [surface, fg] {
        if contrast(cand, against) > contrast(best, against) {
            best = cand;
        }
    }
    best
}

/// Every token, always filled. A token the file set is never overwritten.
pub fn resolve(theme: &SparseTheme) -> Tokens {
    let base = theme.base;
    let set = &theme.set;
    // Only consulted for a key the file did not set.
    let from_base = |k: TokenKey| base_tokens(base).get(k);
    let pick = |k: TokenKey| set.get(&k).copied();

    let bg = pick(TokenKey::Bg).unwrap_or_else(|| from_base(TokenKey::Bg));
    let fg = pick(TokenKey::Fg).unwrap_or_else(|| from_base(TokenKey::Fg));
    let dark = base == Base::Dark;
    let mut out: std::collections::BTreeMap<TokenKey, Color> = std::collections::BTreeMap::new();
    out.insert(TokenKey::Bg, bg);
    out.insert(TokenKey::Fg, fg);

    // Surfaces: bg plus a fixed Oklab step, bg's own a and b kept.
    let bgl = to_oklab(bg);
    let steps = if dark {
        &SURFACE_STEPS_DARK
    } else {
        &SURFACE_STEPS_LIGHT
    };
    for &(key, dl, da, db) in steps {
        let c = pick(key).unwrap_or_else(|| {
            from_oklab(Oklab {
                l: (bgl.l + dl).clamp(0.0, 1.0),
                a: bgl.a + da,
                b: bgl.b + db,
            })
        });
        out.insert(key, c);
    }

    // Text steps with the contrast floor.
    let (t2_0, t3_0) = if dark {
        TEXT_STEPS_DARK
    } else {
        TEXT_STEPS_LIGHT
    };
    let target = CONTRAST_MAX.min(CONTRAST_RATIO * contrast(fg, bg));
    let t3 = lower_t3(fg, bg, t3_0, target);
    let t2 = if t3 < t3_0 { t2_0.min(0.7 * t3) } else { t2_0 };
    let fg_2 = pick(TokenKey::Fg2).unwrap_or_else(|| mix(fg, bg, t2));
    let fg_3 = pick(TokenKey::Fg3).unwrap_or_else(|| mix(fg, bg, t3));
    out.insert(TokenKey::Fg2, fg_2);
    out.insert(TokenKey::Fg3, fg_3);

    // Alpha tokens and the ones that follow fg.
    let (match_pct, sel_pct) = if dark { (14.0, 20.0) } else { (9.0, 12.0) };
    let alpha = |k: TokenKey, pct: f64| pick(k).unwrap_or_else(|| fg.with_alpha_pct(pct));
    out.insert(TokenKey::Line, alpha(TokenKey::Line, 7.0));
    out.insert(TokenKey::LineStrong, alpha(TokenKey::LineStrong, 13.0));
    out.insert(TokenKey::Match, alpha(TokenKey::Match, match_pct));
    out.insert(TokenKey::Selection, alpha(TokenKey::Selection, sel_pct));
    let same_as_fg = |k: TokenKey| pick(k).unwrap_or(fg);
    let match_current = same_as_fg(TokenKey::MatchCurrent);
    let accent = same_as_fg(TokenKey::Accent);
    out.insert(TokenKey::MatchCurrent, match_current);
    out.insert(TokenKey::Accent, accent);
    out.insert(TokenKey::Cursor, same_as_fg(TokenKey::Cursor));

    // The chrome tokens: a theme that leaves them out looks as before.
    for (key, fallback) in [
        (TokenKey::Tab, TokenKey::Hover),
        (TokenKey::TabFg, TokenKey::Fg),
        (TokenKey::TabFg2, TokenKey::Fg2),
        (TokenKey::Border, TokenKey::Line),
    ] {
        let c = pick(key).unwrap_or(out[&fallback]);
        out.insert(key, c);
    }

    let surface = out[&TokenKey::Surface];
    out.insert(
        TokenKey::OnAccent,
        pick(TokenKey::OnAccent).unwrap_or_else(|| pick_on(accent, bg, surface, fg)),
    );
    out.insert(
        TokenKey::OnMatchCurrent,
        pick(TokenKey::OnMatchCurrent).unwrap_or_else(|| pick_on(match_current, bg, surface, fg)),
    );

    // Taken from the base when the file does not set them.
    for key in [
        TokenKey::Scrim,
        TokenKey::Shadow,
        TokenKey::Red,
        TokenKey::Green,
        TokenKey::Yellow,
        TokenKey::Blue,
        TokenKey::Magenta,
        TokenKey::Cyan,
    ] {
        out.insert(key, pick(key).unwrap_or_else(|| from_base(key)));
    }

    // The four neutrals.
    let active = out[&TokenKey::Active];
    let (black, white, bright_black, bright_white) = if dark {
        (active, fg_2, fg_3, fg)
    } else {
        (fg_2, mix(fg, bg, 0.70), fg_3, mix(fg, bg, 0.80))
    };
    out.insert(TokenKey::Black, pick(TokenKey::Black).unwrap_or(black));
    out.insert(TokenKey::White, pick(TokenKey::White).unwrap_or(white));
    out.insert(
        TokenKey::BrightBlack,
        pick(TokenKey::BrightBlack).unwrap_or(bright_black),
    );
    out.insert(
        TokenKey::BrightWhite,
        pick(TokenKey::BrightWhite).unwrap_or(bright_white),
    );

    // Bright hues follow the same theme's normal hue.
    for (bright, normal) in [
        (TokenKey::BrightRed, TokenKey::Red),
        (TokenKey::BrightGreen, TokenKey::Green),
        (TokenKey::BrightYellow, TokenKey::Yellow),
        (TokenKey::BrightBlue, TokenKey::Blue),
        (TokenKey::BrightMagenta, TokenKey::Magenta),
        (TokenKey::BrightCyan, TokenKey::Cyan),
    ] {
        let c = pick(bright).unwrap_or(out[&normal]);
        out.insert(bright, c);
    }

    // Every token is in `out` by now; a value the file set was kept at each step.
    Tokens::from_fn(|k| out[&k])
}

/// How a token is filled when a theme does not set it. The vocabulary is the
/// `derive` field of `theme-tokens.json`.
pub fn derive_rule(key: TokenKey) -> &'static str {
    use TokenKey::*;
    match key {
        Bg => "base-ground",
        Chrome | Surface | Raised | Hover | Active => "step",
        Fg => "base-fg",
        Fg2 | Fg3 => "text-step",
        Line => "fg-alpha:7",
        LineStrong => "fg-alpha:13",
        Accent | MatchCurrent | Cursor | TabFg => "fg",
        Tab => "same:hover",
        TabFg2 => "same:fg-2",
        Border => "same:line",
        OnAccent => "pick-on:accent",
        OnMatchCurrent => "pick-on:match-current",
        Match => "fg-alpha:14|9",
        Selection => "fg-alpha:20|12",
        Scrim | Shadow | Red | Green | Yellow | Blue | Magenta | Cyan => "base",
        Black | White | BrightBlack | BrightWhite => "neutral",
        BrightRed | BrightGreen | BrightYellow | BrightBlue | BrightMagenta | BrightCyan => {
            "same-hue"
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::look::color::oklab_distance;
    use crate::look::format::Format;
    use std::collections::BTreeMap;

    fn c(s: &str) -> Color {
        Color::parse(s).unwrap()
    }

    /// Spec 6.1, both tables: (json key, Kimbo Dark, Kimbo Light), in `ALL` order.
    const TABLE: [(&str, &str, &str); 40] = [
        ("bg", "#121212", "#FCFCFC"),
        ("chrome", "#161616", "#F6F6F5"),
        ("surface", "#1A1A1A", "#FFFFFF"),
        ("raised", "#222222", "#F1F1F0"),
        ("hover", "#262626", "#EDEDEB"),
        ("active", "#2E2E2E", "#E5E5E3"),
        ("line", "#FFFFFF12", "#00000012"),
        ("line-strong", "#FFFFFF21", "#00000021"),
        ("fg", "#F4F4F4", "#0A0A0A"),
        ("fg-2", "#A8A8A8", "#525252"),
        ("fg-3", "#8A8A8A", "#6B6B6B"),
        ("accent", "#F4F4F4", "#0A0A0A"),
        ("on-accent", "#121212", "#FFFFFF"),
        ("match", "#FFFFFF24", "#00000017"),
        ("match-current", "#F4F4F4", "#0A0A0A"),
        ("scrim", "#00000080", "#00000029"),
        ("cursor", "#F4F4F4", "#0A0A0A"),
        ("on-match-current", "#121212", "#FFFFFF"),
        ("shadow", "#0000008C", "#0000001F"),
        ("selection", "#F4F4F433", "#0A0A0A1F"),
        ("tab", "#262626", "#EDEDEB"),
        ("tab-fg", "#F4F4F4", "#0A0A0A"),
        ("tab-fg-2", "#A8A8A8", "#525252"),
        ("border", "#FFFFFF12", "#00000012"),
        ("black", "#2E2E2E", "#525252"),
        ("red", "#E38C82", "#B1433A"),
        ("green", "#A2CC9F", "#3B7A3E"),
        ("yellow", "#DCC793", "#83661A"),
        ("blue", "#A3B8D6", "#3A5E91"),
        ("magenta", "#C7AAD3", "#7A4A8C"),
        ("cyan", "#98C8C5", "#2B716F"),
        ("white", "#A8A8A8", "#AAAAAA"),
        ("bright-black", "#8A8A8A", "#6B6B6B"),
        ("bright-red", "#E38C82", "#B1433A"),
        ("bright-green", "#A2CC9F", "#3B7A3E"),
        ("bright-yellow", "#DCC793", "#83661A"),
        ("bright-blue", "#A3B8D6", "#3A5E91"),
        ("bright-magenta", "#C7AAD3", "#7A4A8C"),
        ("bright-cyan", "#98C8C5", "#2B716F"),
        ("bright-white", "#F4F4F4", "#C4C4C4"),
    ];

    fn builtin(base: Base) -> Tokens {
        let bytes = match base {
            Base::Dark => include_str!("../themes/next/kimbo-dark.json"),
            Base::Light => include_str!("../themes/next/kimbo-light.json"),
        };
        resolve(&parse(bytes.as_bytes()).unwrap())
    }

    #[test]
    fn builtins_are_exactly_the_token_table() {
        let (dark, light) = (builtin(Base::Dark), builtin(Base::Light));
        assert_eq!(TABLE.len(), TokenKey::ALL.len());
        for (key, (name, d, l)) in TokenKey::ALL.into_iter().zip(TABLE) {
            assert_eq!(key.json_key(), name);
            assert_eq!(dark.get(key).to_hex(), d, "dark {name}");
            assert_eq!(light.get(key).to_hex(), l, "light {name}");
            assert_eq!(base_tokens(Base::Dark).get(key), dark.get(key));
            assert_eq!(base_tokens(Base::Light).get(key), light.get(key));
        }
    }

    #[test]
    fn builtin_files_set_every_token_explicitly() {
        for (bytes, base) in [
            (include_str!("../themes/next/kimbo-dark.json"), Base::Dark),
            (include_str!("../themes/next/kimbo-light.json"), Base::Light),
        ] {
            let t = parse(bytes.as_bytes()).unwrap();
            assert_eq!(t.format, Format::New);
            assert_eq!(t.base, base);
            assert_eq!(t.set.len(), 36);
            assert!(t.warnings.is_empty());
            assert_eq!(t.author, "lucatescari");
            assert_eq!(t.version, "2.0.0");
        }
    }

    #[test]
    fn sparse_bg_fg_derives_the_table() {
        for base in [Base::Dark, Base::Light] {
            let full = builtin(base);
            let sparse = SparseTheme {
                name: String::new(),
                base,
                author: String::new(),
                version: String::new(),
                set: BTreeMap::from([(TokenKey::Bg, full.bg), (TokenKey::Fg, full.fg)]),
                format: Format::New,
                warnings: vec![],
            };
            let got = resolve(&sparse);
            for key in [
                TokenKey::Chrome,
                TokenKey::Surface,
                TokenKey::Raised,
                TokenKey::Hover,
                TokenKey::Active,
                TokenKey::Fg2,
                TokenKey::Fg3,
                TokenKey::OnAccent,
                TokenKey::Black,
                TokenKey::White,
                TokenKey::BrightBlack,
                TokenKey::BrightWhite,
                TokenKey::Cursor,
                TokenKey::Selection,
                TokenKey::MatchCurrent,
                TokenKey::Accent,
                // Line, LineStrong and Match are left out of this list on purpose:
                // the table writes them as pure white or black at the given
                // alpha, while the rule takes fg at that alpha (#F4F4F4 on dark),
                // so their RGB differs. Match is checked for alpha below.
            ] {
                assert_eq!(got.get(key), full.get(key), "{base:?} {key:?}");
            }
            assert_eq!(
                got.get(TokenKey::Match).a,
                full.get(TokenKey::Match).a,
                "{base:?} match alpha"
            );
        }
    }

    fn golden(path_bytes: &[u8], base: Base) -> Tokens {
        let t = parse(path_bytes).unwrap();
        assert_eq!(t.format, Format::Legacy);
        assert_eq!(t.base, base);
        resolve(&t)
    }

    fn assert_golden(t: &Tokens, expect: &[(TokenKey, &str)]) {
        for (k, hex) in expect {
            assert_eq!(t.get(*k).to_hex(), *hex, "{k:?}");
        }
    }

    #[test]
    fn legacy_kimbo_dark_ports_to_golden() {
        use TokenKey::*;
        let t = golden(include_bytes!("../themes/kimbo-dark.json"), Base::Dark);
        assert_golden(
            &t,
            &[
                (Bg, "#1A1A1A"),
                (Chrome, "#141414"),
                (Surface, "#222222"),
                (Raised, "#2B2B2B"),
                (Hover, "#2F2F2F"),
                (Active, "#373737"),
                (Line, "#D4D4D412"),
                (LineStrong, "#D4D4D421"),
                (Fg, "#D4D4D4"),
                (Fg2, "#9A9A9A"),
                (Fg3, "#828282"),
                (Accent, "#569CD6"),
                (OnAccent, "#1A1A1A"),
                (Match, "#D4D4D424"),
                (MatchCurrent, "#D4D4D4"),
                (OnMatchCurrent, "#1A1A1A"),
                (Scrim, "#00000080"),
                (Shadow, "#0000008C"),
                (Cursor, "#E0E0E0"),
                (Selection, "#404040"),
            ],
        );
        let ansi = [
            "#3B3B3B", "#F44747", "#6A9955", "#D7BA7D", "#569CD6", "#C586C0", "#4EC9B0", "#D4D4D4",
            "#808080", "#F44747", "#6A9955", "#D7BA7D", "#569CD6", "#C586C0", "#4EC9B0", "#E0E0E0",
        ];
        assert_eq!(t.ansi.map(|c| c.to_hex()), ansi);
    }

    #[test]
    fn legacy_kimbo_light_ports_to_golden() {
        use TokenKey::*;
        let bytes = include_bytes!("../themes/kimbo-light.json");
        let t = golden(bytes, Base::Light);
        assert_golden(
            &t,
            &[
                (Bg, "#F5F2EB"),
                (Fg, "#2A2A2A"),
                (Chrome, "#ECEBE4"),
                (Surface, "#F8F5EE"),
                (Raised, "#EAE7DF"),
                (Hover, "#E6E3DA"),
                (Active, "#DEDBD2"),
                (Fg2, "#595857"),
                (Fg3, "#6F6E6B"),
                (Line, "#2A2A2A12"),
                (LineStrong, "#2A2A2A21"),
                (Accent, "#2E6FA6"),
                (OnAccent, "#F8F5EE"),
                (Match, "#2A2A2A17"),
                (MatchCurrent, "#2A2A2A"),
                (OnMatchCurrent, "#F8F5EE"),
                (Scrim, "#00000029"),
                (Shadow, "#0000001F"),
            ],
        );
        // ANSI 0..15 equal the file's 16 terminal.ansi* values.
        let file: serde_json::Value = serde_json::from_slice(bytes).unwrap();
        let names = [
            "Black",
            "Red",
            "Green",
            "Yellow",
            "Blue",
            "Magenta",
            "Cyan",
            "White",
            "BrightBlack",
            "BrightRed",
            "BrightGreen",
            "BrightYellow",
            "BrightBlue",
            "BrightMagenta",
            "BrightCyan",
            "BrightWhite",
        ];
        for (i, n) in names.iter().enumerate() {
            let v = file["colors"][format!("terminal.ansi{n}")]
                .as_str()
                .unwrap();
            assert_eq!(t.ansi[i], c(v), "ansi {i}");
        }
    }

    #[test]
    fn mocha_cross_check_stays_close() {
        use TokenKey::*;
        let bytes = include_bytes!("../../tests/look_fixtures/catppuccin-mocha-legacy.json");
        let t = resolve(&parse(bytes).unwrap());
        assert_golden(
            &t,
            &[
                (Chrome, "#181825"),
                (Surface, "#262737"),
                (Raised, "#2F2F40"),
                (Hover, "#333345"),
                (Active, "#3B3C4D"),
                (Fg2, "#969DB7"),
                (Fg3, "#80859E"),
                (Accent, "#89B4FA"),
            ],
        );
        for (k, designer) in [
            (Chrome, "#181825"),
            (Surface, "#1E1E2E"),
            (Raised, "#313244"),
            (Hover, "#313244"),
            (Active, "#45475A"),
            (Fg2, "#A6ADC8"),
            (Fg3, "#9399B2"),
        ] {
            let d = oklab_distance(t.get(k), c(designer));
            assert!(d <= 0.07, "{k:?} distance {d}");
        }
    }

    #[test]
    fn four_token_example_resolves_with_floor() {
        let bytes = include_bytes!("../../tests/look_fixtures/catppuccin-4-token.json");
        let t = resolve(&parse(bytes).unwrap());
        assert_eq!(t.accent, c("#CBA6F7"));
        assert_eq!(t.get(TokenKey::Red), c("#F38BA8"));
        assert_eq!(t.bg, c("#1E1E2E"));
        assert_eq!(t.fg, c("#CDD6F4"));
        let target = 4.5f64.min(0.85 * contrast(t.fg, t.bg));
        assert!(contrast(t.fg_3, t.bg) >= target - 1e-9);
    }

    #[test]
    fn contrast_floor_stops_at_the_minimum_for_an_unreachable_target() {
        let (fg, bg) = (c("#F4F4F4"), c("#121212"));
        let t3 = lower_t3(fg, bg, TEXT_STEPS_DARK.1, 100.0);
        assert!(t3 <= 0.05 + 1e-9, "t3 {t3}");
        assert!((t3 - 0.05).abs() < 0.01 + 1e-9, "t3 {t3}");
        // A reachable target stops early, at the first level that meets it.
        let t3 = lower_t3(fg, bg, TEXT_STEPS_DARK.1, 4.5);
        assert!((t3 - 0.425).abs() < 1e-12);
    }

    #[test]
    fn flat_theme_resolves_without_panic_and_stays_opaque() {
        let mut set = BTreeMap::new();
        set.insert(TokenKey::Bg, c("#808080"));
        set.insert(TokenKey::Fg, c("#808080"));
        let sparse = SparseTheme {
            name: String::new(),
            base: Base::Dark,
            author: String::new(),
            version: String::new(),
            set,
            format: Format::New,
            warnings: vec![],
        };
        let t = resolve(&sparse);
        assert_eq!(t.fg_2.a, 255);
        assert_eq!(t.fg_3.a, 255);
    }

    #[test]
    fn derive_rule_vocabulary_is_closed() {
        let vocab = [
            "base-ground",
            "step",
            "text-step",
            "base-fg",
            "fg",
            "fg-alpha:7",
            "fg-alpha:13",
            "fg-alpha:14|9",
            "fg-alpha:20|12",
            "pick-on:accent",
            "pick-on:match-current",
            "base",
            "neutral",
            "same-hue",
            "same:hover",
            "same:fg-2",
            "same:line",
        ];
        for k in TokenKey::ALL {
            assert!(vocab.contains(&derive_rule(k)), "{k:?}");
        }
        assert_eq!(derive_rule(TokenKey::Fg), "base-fg");
        assert_eq!(derive_rule(TokenKey::Accent), "fg");
        assert_eq!(derive_rule(TokenKey::BrightRed), "same-hue");
    }

    #[test]
    fn file_values_are_never_overwritten() {
        let mut set = BTreeMap::new();
        set.insert(TokenKey::Bg, c("#101010"));
        set.insert(TokenKey::Fg, c("#EEEEEE"));
        set.insert(TokenKey::Hover, c("#123456"));
        set.insert(TokenKey::BrightRed, c("#ABCDEF"));
        set.insert(TokenKey::Fg3, c("#654321"));
        let sparse = SparseTheme {
            name: String::new(),
            base: Base::Dark,
            author: String::new(),
            version: String::new(),
            set,
            format: Format::New,
            warnings: vec![],
        };
        let t = resolve(&sparse);
        assert_eq!(t.hover, c("#123456"));
        assert_eq!(t.get(TokenKey::BrightRed), c("#ABCDEF"));
        assert_eq!(t.fg_3, c("#654321"));
    }
}
