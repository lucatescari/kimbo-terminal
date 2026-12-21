//! Reading theme files: the new `tokens` format and Kimbo 1's `colors` format.

use std::collections::BTreeMap;

use serde_json::Value;

use super::color::Color;
use super::derive::infer_base;
use super::tokens::{Base, TokenKey};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    New,
    Legacy,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ParseWarning {
    BothFormats,
    InvalidValue { key: String, value: String },
    UnknownKey(String),
}

/// What a file says, before derivation: only the tokens it set.
#[derive(Clone, Debug)]
pub struct SparseTheme {
    pub name: String,
    pub base: Base,
    pub author: String,
    pub version: String,
    pub set: BTreeMap<TokenKey, Color>,
    pub format: Format,
    pub warnings: Vec<ParseWarning>,
}

/// The 26 legacy keys that become tokens.
pub const LEGACY_KEY_MAP: &[(&str, TokenKey)] = &[
    ("terminal.background", TokenKey::Bg),
    ("terminal.foreground", TokenKey::Fg),
    ("terminal.cursor", TokenKey::Cursor),
    ("terminal.selectionBackground", TokenKey::Selection),
    ("terminal.ansiBlack", TokenKey::Black),
    ("terminal.ansiRed", TokenKey::Red),
    ("terminal.ansiGreen", TokenKey::Green),
    ("terminal.ansiYellow", TokenKey::Yellow),
    ("terminal.ansiBlue", TokenKey::Blue),
    ("terminal.ansiMagenta", TokenKey::Magenta),
    ("terminal.ansiCyan", TokenKey::Cyan),
    ("terminal.ansiWhite", TokenKey::White),
    ("terminal.ansiBrightBlack", TokenKey::BrightBlack),
    ("terminal.ansiBrightRed", TokenKey::BrightRed),
    ("terminal.ansiBrightGreen", TokenKey::BrightGreen),
    ("terminal.ansiBrightYellow", TokenKey::BrightYellow),
    ("terminal.ansiBrightBlue", TokenKey::BrightBlue),
    ("terminal.ansiBrightMagenta", TokenKey::BrightMagenta),
    ("terminal.ansiBrightCyan", TokenKey::BrightCyan),
    ("terminal.ansiBrightWhite", TokenKey::BrightWhite),
    ("titleBar.background", TokenKey::Chrome),
    ("panel.activeBorder", TokenKey::Accent),
    ("tab.activeBackground", TokenKey::Tab),
    ("tab.activeForeground", TokenKey::TabFg),
    ("tab.inactiveForeground", TokenKey::TabFg2),
    ("panel.border", TokenKey::Border),
];

/// Legacy keys that exist in Kimbo 1's files but map to no token.
/// Kimbo 2's inactive tabs have no fill, so the old one has no place.
pub const LEGACY_UNUSED_KEYS: &[&str] = &["tab.inactiveBackground"];

fn text(v: &Value, key: &str) -> String {
    v.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

fn shown(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn read_color(
    key: &str,
    value: &Value,
    token: TokenKey,
    set: &mut BTreeMap<TokenKey, Color>,
    warnings: &mut Vec<ParseWarning>,
) {
    match value.as_str().and_then(Color::parse) {
        Some(c) => {
            set.insert(token, c);
        }
        None => {
            log::warn!("theme value for '{key}' is not #RRGGBB or #RRGGBBAA, ignored");
            warnings.push(ParseWarning::InvalidValue {
                key: key.to_string(),
                value: shown(value),
            });
        }
    }
}

/// Why a theme file could not be read.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ParseError {
    #[error("not JSON: {0}")]
    NotJson(serde_json::Error),
    #[error("theme file is not a JSON object")]
    NotAnObject,
    #[error("theme file has neither 'tokens' nor 'colors'")]
    NoColors,
}

/// Detects the format (an object with `tokens` is new, one with `colors` is
/// legacy, both: new wins) and returns only what the file set.
pub fn parse(bytes: &[u8]) -> Result<SparseTheme, ParseError> {
    let root: Value = serde_json::from_slice(bytes).map_err(ParseError::NotJson)?;
    if !root.is_object() {
        return Err(ParseError::NotAnObject);
    }
    let new_map = root.get("tokens").and_then(Value::as_object);
    let legacy_map = root.get("colors").and_then(Value::as_object);

    let mut set = BTreeMap::new();
    let mut warnings = Vec::new();
    let format;
    let declared_base: Option<Base>;

    if let Some(tokens) = new_map {
        format = Format::New;
        if legacy_map.is_some() {
            log::warn!("theme file has both 'tokens' and 'colors', using 'tokens'");
            warnings.push(ParseWarning::BothFormats);
        }
        for (k, v) in tokens {
            match TokenKey::from_json_key(k) {
                Some(token) => read_color(k, v, token, &mut set, &mut warnings),
                None => {
                    log::debug!("unknown theme token '{k}' ignored");
                    warnings.push(ParseWarning::UnknownKey(k.clone()));
                }
            }
        }
        declared_base = parse_base(root.get("base"));
    } else if let Some(colors) = legacy_map {
        format = Format::Legacy;
        for (k, v) in colors {
            if let Some((_, token)) = LEGACY_KEY_MAP.iter().find(|(name, _)| name == k) {
                read_color(k, v, *token, &mut set, &mut warnings);
            } else if !LEGACY_UNUSED_KEYS.contains(&k.as_str()) {
                log::debug!("unknown legacy theme key '{k}' ignored");
                warnings.push(ParseWarning::UnknownKey(k.clone()));
            }
        }
        declared_base = parse_base(root.get("type"));
    } else {
        return Err(ParseError::NoColors);
    }

    let base = declared_base.unwrap_or_else(|| match set.get(&TokenKey::Bg) {
        Some(bg) => infer_base(*bg),
        None => Base::Dark,
    });

    Ok(SparseTheme {
        name: text(&root, "name"),
        base,
        author: text(&root, "author"),
        version: text(&root, "version"),
        set,
        format,
        warnings,
    })
}

fn parse_base(v: Option<&Value>) -> Option<Base> {
    let s = v?.as_str()?;
    if s.eq_ignore_ascii_case("dark") {
        Some(Base::Dark)
    } else if s.eq_ignore_ascii_case("light") {
        Some(Base::Light)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::look::derive::resolve;

    #[test]
    fn unreadable_files_say_why() {
        let not_json = parse(b"{").unwrap_err();
        assert!(matches!(not_json, ParseError::NotJson(_)));
        assert!(not_json.to_string().starts_with("not JSON: "));
        let array = parse(b"[]").unwrap_err();
        assert!(matches!(array, ParseError::NotAnObject));
        assert_eq!(array.to_string(), "theme file is not a JSON object");
        let empty = parse(b"{}").unwrap_err();
        assert!(matches!(empty, ParseError::NoColors));
        assert_eq!(
            empty.to_string(),
            "theme file has neither 'tokens' nor 'colors'"
        );
    }

    fn c(s: &str) -> Color {
        Color::parse(s).unwrap()
    }

    #[test]
    fn detects_new_and_legacy() {
        let n = parse(br##"{"tokens":{"bg":"#101010"}}"##).unwrap();
        assert_eq!(n.format, Format::New);
        assert!(n.warnings.is_empty());
        let l = parse(br##"{"colors":{"terminal.background":"#101010"}}"##).unwrap();
        assert_eq!(l.format, Format::Legacy);
        assert!(l.warnings.is_empty());
    }

    #[test]
    fn both_formats_new_wins_with_warning() {
        let t =
            parse(br##"{"tokens":{"bg":"#111111"},"colors":{"terminal.background":"#222222"}}"##)
                .unwrap();
        assert_eq!(t.format, Format::New);
        assert_eq!(t.set.get(&TokenKey::Bg), Some(&c("#111111")));
        assert_eq!(t.warnings, vec![ParseWarning::BothFormats]);
    }

    #[test]
    fn neither_format_is_an_error() {
        assert!(parse(br#"{"name":"x"}"#).is_err());
    }

    #[test]
    fn invalid_value_is_unset_and_warned() {
        let t = parse(br##"{"tokens":{"bg":"#12"}}"##).unwrap();
        assert!(!t.set.contains_key(&TokenKey::Bg));
        assert!(t.warnings.contains(&ParseWarning::InvalidValue {
            key: "bg".into(),
            value: "#12".into()
        }));
        assert_eq!(resolve(&t).bg, crate::look::derive::base_tokens(t.base).bg);
    }

    #[test]
    fn unknown_key_is_ignored() {
        let t = parse(br##"{"tokens":{"glow":"#FFFFFF"}}"##).unwrap();
        assert!(t.set.is_empty());
        assert_eq!(t.warnings, vec![ParseWarning::UnknownKey("glow".into())]);
    }

    #[test]
    fn missing_base_is_inferred_from_bg() {
        let b = |s: &[u8]| parse(s).unwrap().base;
        assert_eq!(b(br##"{"tokens":{"bg":"#FCFCFC"}}"##), Base::Light);
        assert_eq!(b(br##"{"tokens":{"bg":"#121212"}}"##), Base::Dark);
        assert_eq!(
            b(br##"{"type":"high-contrast","colors":{"terminal.background":"#F5F2EB"}}"##),
            Base::Light
        );
    }

    #[test]
    fn legacy_missing_keys_are_not_defaulted() {
        let t = parse(
            br##"{"colors":{"terminal.background":"#101010","terminal.foreground":"#EEEEEE"}}"##,
        )
        .unwrap();
        let keys: Vec<_> = t.set.keys().copied().collect();
        assert_eq!(keys, vec![TokenKey::Bg, TokenKey::Fg]);
    }

    #[test]
    fn legacy_unused_keys_do_not_warn_unknown_ones_do() {
        let t = parse(br##"{"colors":{"tab.inactiveBackground":"#101010","foo.bar":"#303030"}}"##)
            .unwrap();
        assert!(t.set.is_empty());
        assert_eq!(t.warnings, vec![ParseWarning::UnknownKey("foo.bar".into())]);
    }

    #[test]
    fn legacy_key_map_has_26_distinct_entries() {
        assert_eq!(LEGACY_KEY_MAP.len(), 26);
        let toks: std::collections::BTreeSet<_> = LEGACY_KEY_MAP.iter().map(|(_, t)| *t).collect();
        assert_eq!(toks.len(), 26);
        assert_eq!(LEGACY_UNUSED_KEYS.len(), 1);
    }

    #[test]
    fn legacy_tab_and_border_keys_become_the_chrome_tokens() {
        let t = parse(
            br##"{"colors":{"tab.activeBackground":"#2B1628","tab.activeForeground":"#FF8C2E","tab.inactiveForeground":"#9A6F6A","panel.border":"#5C2C1C"}}"##,
        )
        .unwrap();
        assert!(t.warnings.is_empty(), "{:?}", t.warnings);
        let r = resolve(&t);
        assert_eq!(r.tab, c("#2B1628"));
        assert_eq!(r.tab_fg, c("#FF8C2E"));
        assert_eq!(r.tab_fg_2, c("#9A6F6A"));
        assert_eq!(r.border, c("#5C2C1C"));
    }

    #[test]
    fn odd_theme_files_never_panic() {
        let cases: [&[u8]; 6] = [
            b"",
            b"[]",
            b"null",
            br#"{"tokens": 5}"#,
            br##"{"tokens":{"bg":"#fff","fg":"rgb(1,2,3)","accent":"#CBA6F7"}}"##,
            br##"{"colors":{"terminal.background":"#ABCDEF"}}"##,
        ];
        for (i, bytes) in cases.iter().enumerate() {
            if let Ok(t) = parse(bytes) {
                let _ = resolve(&t);
                if i == 5 {
                    assert_eq!(resolve(&t).bg, c("#ABCDEF"));
                    assert_eq!(t.name, "");
                }
            } else {
                assert!(i < 4, "case {i} should parse");
            }
        }
    }
}
