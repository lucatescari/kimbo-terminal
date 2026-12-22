//! Cleaning names and titles that came from a program or the user before
//! Kimbo shows them.

use std::path::Path;

/// The longest tab name, in characters.
pub const TITLE_MAX_CHARS: usize = 64;

/// Unicode's bidirectional formatting characters (the Arabic letter
/// mark, marks, embeddings, overrides and isolates: U+061C, U+200E,
/// U+200F, U+202A to U+202E, U+2066 to U+2069), which could reorder the
/// text around them. The one list every name and title cleaner uses.
pub fn is_bidi_control(c: char) -> bool {
    matches!(
        c,
        '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
    )
}

/// Whether `c` may be shown as it is: not a control character and not a
/// bidirectional control.
pub fn is_shown(c: char) -> bool {
    !c.is_control() && !is_bidi_control(c)
}

/// `raw` as a tab name: control characters (line breaks and tabs
/// included) and bidirectional controls dropped, trimmed, cut to
/// [`TITLE_MAX_CHARS`]. `None` when nothing is left.
pub fn clean_title(raw: &str) -> Option<String> {
    let kept: String = raw.chars().filter(|&c| is_shown(c)).collect();
    let cut: String = kept.trim().chars().take(TITLE_MAX_CHARS).collect();
    let cut = cut.trim_end();
    (!cut.is_empty()).then(|| cut.to_string())
}

/// `path` with `home` written as `~`; only a whole leading component
/// counts (`/Users/ab` is not under `/Users/a`).
pub fn tilde(path: &Path, home: Option<&Path>) -> String {
    if let Some(rest) = home.and_then(|home| path.strip_prefix(home).ok()) {
        if rest.as_os_str().is_empty() {
            return "~".to_string();
        }
        return format!("~/{}", rest.display());
    }
    path.display().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_title_strips_controls_and_bidi() {
        assert_eq!(clean_title("  api  ").as_deref(), Some("api"));
        assert_eq!(clean_title("a\nb\tc\u{1b}[31m").as_deref(), Some("abc[31m"));
        assert_eq!(
            clean_title("x\u{202E}yz\u{2066}\u{200F}").as_deref(),
            Some("xyz")
        );
        assert_eq!(clean_title(" \n\u{202E} "), None);
        assert_eq!(clean_title(""), None);
    }

    #[test]
    fn clean_title_caps_the_length_in_characters() {
        let long = "é".repeat(TITLE_MAX_CHARS + 30);
        assert_eq!(clean_title(&long).unwrap().chars().count(), TITLE_MAX_CHARS);
    }

    #[test]
    fn bidi_controls_are_the_listed_ones() {
        for c in [
            '\u{061C}', '\u{200E}', '\u{200F}', '\u{202A}', '\u{202E}', '\u{2066}', '\u{2069}',
        ] {
            assert!(is_bidi_control(c), "{c:?}");
        }
        for c in ['a', '\u{2029}', '\u{2065}', '\u{206A}', '\u{202F}'] {
            assert!(!is_bidi_control(c), "{c:?}");
        }
    }
}
