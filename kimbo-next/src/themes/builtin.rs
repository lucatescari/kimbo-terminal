//! The built-in themes: kimbo-config's Kimbo Dark and Light, plus the
//! classic pair ported from today's two built-ins.

use anyhow::{anyhow, Result};
use kimbo_config::look::{parse, resolve, LookTheme, Origin, TokenKey, Tokens};

/// Kimbo Next's built-ins, in the grid's order.
pub const BUILTIN_SLUGS: [&str; 4] = [
    "kimbo-dark",
    "kimbo-light",
    "kimbo-classic-dark",
    "kimbo-classic-light",
];

/// The theme for a built-in slug: kimbo-config's two, or a classic file.
pub fn builtin(slug: &str) -> Option<LookTheme> {
    let json = match slug {
        "kimbo-classic-dark" => include_str!("../../assets/themes/kimbo-classic-dark.json"),
        "kimbo-classic-light" => include_str!("../../assets/themes/kimbo-classic-light.json"),
        _ => return kimbo_config::look::builtin(slug),
    };
    let sparse = parse(json.as_bytes()).expect("embedded classic theme parses");
    let tokens = resolve(&sparse);
    Some(LookTheme {
        slug: slug.to_string(),
        name: sparse.name,
        base: sparse.base,
        author: sparse.author,
        version: sparse.version,
        origin: Origin::Builtin,
        tokens,
    })
}

pub fn is_builtin(slug: &str) -> bool {
    BUILTIN_SLUGS.contains(&slug)
}

/// The 1c port rule as a pure function: a legacy `colors` theme in, the new
/// format out with every token written (nothing left to derive at load
/// time), keys in `TokenKey::ALL` order. "Kimbo Dark" becomes "Kimbo Classic
/// Dark" so the port sits beside the new Kimbo Dark.
pub fn port_legacy(json: &str) -> Result<String> {
    let sparse = parse(json.as_bytes())?;
    if sparse.format != kimbo_config::look::Format::Legacy {
        return Err(anyhow!("not a legacy theme"));
    }
    let tokens: Tokens = resolve(&sparse);
    let name = match sparse.name.strip_prefix("Kimbo ") {
        Some(rest) => format!("Kimbo Classic {rest}"),
        None => sparse.name.clone(),
    };
    let base = match sparse.base {
        kimbo_config::look::Base::Dark => "dark",
        kimbo_config::look::Base::Light => "light",
    };
    let q = |s: &str| serde_json::to_string(s).expect("a string serialises");
    let mut out = String::from("{\n");
    out += &format!("  \"name\": {},\n", q(&name));
    out += &format!("  \"base\": \"{base}\",\n");
    out += &format!("  \"author\": {},\n", q(&sparse.author));
    out += &format!("  \"version\": {},\n", q(&sparse.version));
    out += "  \"tokens\": {\n";
    let n = TokenKey::ALL.len();
    for (i, key) in TokenKey::ALL.iter().enumerate() {
        let comma = if i + 1 < n { "," } else { "" };
        out += &format!(
            "    \"{}\": \"{}\"{comma}\n",
            key.json_key(),
            tokens.get(*key).to_hex()
        );
    }
    out += "  }\n}\n";
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kimbo_config::look::{parse, Base, Color, TokenKey};

    fn c(s: &str) -> Color {
        Color::parse(s).unwrap()
    }

    fn check(slug: &str, base: Base, want: &[(TokenKey, &str)]) {
        let t = builtin(slug).unwrap_or_else(|| panic!("{slug} is not built in"));
        assert_eq!(t.base, base);
        for (key, hex) in want {
            assert_eq!(t.tokens.get(*key), c(hex), "{slug} {key:?}");
        }
    }

    const ANSI: [TokenKey; 16] = [
        TokenKey::Black,
        TokenKey::Red,
        TokenKey::Green,
        TokenKey::Yellow,
        TokenKey::Blue,
        TokenKey::Magenta,
        TokenKey::Cyan,
        TokenKey::White,
        TokenKey::BrightBlack,
        TokenKey::BrightRed,
        TokenKey::BrightGreen,
        TokenKey::BrightYellow,
        TokenKey::BrightBlue,
        TokenKey::BrightMagenta,
        TokenKey::BrightCyan,
        TokenKey::BrightWhite,
    ];

    /// The ANSI values of the legacy file, which the port keeps as they are.
    fn legacy_ansi(json: &str) -> Vec<(TokenKey, String)> {
        let v: serde_json::Value = serde_json::from_str(json).unwrap();
        ANSI.iter()
            .zip([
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
            ])
            .map(|(k, n)| {
                let s = v["colors"][format!("terminal.ansi{n}")].as_str().unwrap();
                (*k, s.to_uppercase())
            })
            .collect()
    }

    #[test]
    fn classic_dark_matches_the_golden_table() {
        use TokenKey::*;
        check(
            "kimbo-classic-dark",
            Base::Dark,
            &[
                (Bg, "#1A1A1A"),
                (Chrome, "#141414"),
                (Surface, "#222222"),
                (Raised, "#2B2B2B"),
                (Hover, "#2F2F2F"),
                (Active, "#373737"),
                (Fg, "#D4D4D4"),
                (Fg2, "#9A9A9A"),
                (Fg3, "#828282"),
                (Accent, "#569CD6"),
                (OnAccent, "#1A1A1A"),
                (Line, "#D4D4D412"),
                (LineStrong, "#D4D4D421"),
                (Match, "#D4D4D424"),
                (Cursor, "#E0E0E0"),
                (Selection, "#404040"),
            ],
        );
        let ansi = legacy_ansi(include_str!(
            "../../../crates/kimbo-config/src/themes/kimbo-dark.json"
        ));
        let t = builtin("kimbo-classic-dark").unwrap();
        for (k, hex) in ansi {
            assert_eq!(t.tokens.get(k), c(&hex), "{k:?}");
        }
    }

    #[test]
    fn classic_light_matches_the_golden_table() {
        use TokenKey::*;
        check(
            "kimbo-classic-light",
            Base::Light,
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
                (Accent, "#2E6FA6"),
                (OnAccent, "#F8F5EE"),
                (Match, "#2A2A2A17"),
                (Scrim, "#00000029"),
                (Shadow, "#0000001F"),
            ],
        );
        let ansi = legacy_ansi(include_str!(
            "../../../crates/kimbo-config/src/themes/kimbo-light.json"
        ));
        let t = builtin("kimbo-classic-light").unwrap();
        for (k, hex) in ansi {
            assert_eq!(t.tokens.get(k), c(&hex), "{k:?}");
        }
    }

    fn regen_or_equal(legacy: &str, asset: &str, name: &str) {
        let ported = port_legacy(legacy).unwrap();
        if std::env::var("KIMBO_NEXT_REGEN_THEMES").as_deref() == Ok("1") {
            let path = format!("{}/assets/themes/{name}.json", env!("CARGO_MANIFEST_DIR"));
            std::fs::write(path, &ported).unwrap();
            return;
        }
        assert_eq!(
            ported, asset,
            "assets/themes/{name}.json is not the port of the legacy file; \
             regenerate with KIMBO_NEXT_REGEN_THEMES=1 cargo test checked_in_files"
        );
    }

    #[test]
    fn checked_in_files_equal_the_port() {
        regen_or_equal(
            include_str!("../../../crates/kimbo-config/src/themes/kimbo-dark.json"),
            include_str!("../../assets/themes/kimbo-classic-dark.json"),
            "kimbo-classic-dark",
        );
        regen_or_equal(
            include_str!("../../../crates/kimbo-config/src/themes/kimbo-light.json"),
            include_str!("../../assets/themes/kimbo-classic-light.json"),
            "kimbo-classic-light",
        );
    }

    #[test]
    fn every_builtin_loads_and_is_listed() {
        for slug in BUILTIN_SLUGS {
            let t = builtin(slug).unwrap_or_else(|| panic!("{slug}"));
            assert_eq!(t.slug, slug);
            assert!(is_builtin(slug));
        }
        assert!(!is_builtin("nord"));
        let listed: Vec<String> = crate::look::Look::builtin_default()
            .themes
            .into_iter()
            .map(|e| e.slug)
            .collect();
        assert_eq!(listed, BUILTIN_SLUGS);
    }

    #[test]
    fn ported_files_pass_the_contract() {
        for json in [
            include_str!("../../assets/themes/kimbo-classic-dark.json"),
            include_str!("../../assets/themes/kimbo-classic-light.json"),
        ] {
            let s = parse(json.as_bytes()).unwrap();
            assert_eq!(s.format, kimbo_config::look::Format::New);
            assert!(s.warnings.is_empty(), "{:?}", s.warnings);
            assert_eq!(s.set.len(), TokenKey::ALL.len(), "every token is written");
        }
    }
}
