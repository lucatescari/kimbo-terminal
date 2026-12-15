//! Scheme gate for links handed to the system opener (an OSC 8 URI is chosen
//! by whatever writes to the pane, so only a few schemes may pass).

const ALLOWED: [&str; 4] = ["http", "https", "mailto", "tel"];

pub(super) fn trimmable(c: char) -> bool {
    c.is_whitespace() || matches!(c, '\u{0}'..='\u{1f}' | '\u{7f}'..='\u{9f}')
}

/// The lowercased scheme of `uri` (RFC 3986 shape, then a colon), or None.
fn scheme_of(uri: &str) -> Option<String> {
    let s = uri.trim_matches(trimmable);
    let colon = s.find(':')?;
    let scheme = &s[..colon];
    let mut chars = scheme.chars();
    if !chars.next()?.is_ascii_alphabetic() {
        return None;
    }
    if !chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')) {
        return None;
    }
    Some(scheme.to_ascii_lowercase())
}

/// Whether a terminal link may be handed to the system opener.
pub fn is_allowed_uri(uri: &str) -> bool {
    scheme_of(uri).is_some_and(|s| ALLOWED.contains(&s.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allows_the_schemes_terminal_links_legitimately_use() {
        assert!(is_allowed_uri("https://example.com/x"));
        assert!(is_allowed_uri("http://example.com"));
        assert!(is_allowed_uri("mailto:someone@example.com"));
        assert!(is_allowed_uri("tel:+15551234567"));
        assert!(!is_allowed_uri("file:///Users/me/notes.md"));
    }

    #[test]
    fn rejects_script_and_data_uris() {
        assert!(!is_allowed_uri("javascript:alert(1)"));
        assert!(!is_allowed_uri("data:text/html,<script>alert(1)</script>"));
        assert!(!is_allowed_uri("vbscript:msgbox(1)"));
    }

    #[test]
    fn rejects_custom_protocol_handlers_registered_by_installed_apps() {
        assert!(!is_allowed_uri("ms-msdt:/id PCWDiagnostic"));
        assert!(!is_allowed_uri("zoommtg://zoom.us/join?confno=1"));
        assert!(!is_allowed_uri("kimbo://whatever"));
    }

    #[test]
    fn matches_the_scheme_case_insensitively_both_ways() {
        assert!(is_allowed_uri("HTTPS://example.com"));
        assert!(!is_allowed_uri("JavaScript:alert(1)"));
        assert!(!is_allowed_uri("JAVASCRIPT:alert(1)"));
    }

    #[test]
    fn rejects_a_scheme_smuggled_past_a_leading_space_or_control_character() {
        assert!(!is_allowed_uri(" javascript:alert(1)"));
        assert!(!is_allowed_uri("\tjavascript:alert(1)"));
        assert!(!is_allowed_uri("\njavascript:alert(1)"));
        assert!(!is_allowed_uri("\u{0}javascript:alert(1)"));
        assert!(!is_allowed_uri("\u{0}javascript:x"));
    }

    #[test]
    fn rejects_a_uri_with_no_scheme_at_all() {
        assert!(!is_allowed_uri("example.com"));
        assert!(!is_allowed_uri("/etc/passwd"));
        assert!(!is_allowed_uri(""));
        assert!(!is_allowed_uri("noscheme"));
    }

    #[test]
    fn does_not_accept_a_prefix_that_merely_starts_with_an_allowed_scheme_name() {
        assert!(!is_allowed_uri("https-evil://example.com"));
        assert!(!is_allowed_uri("httpsx:payload"));
        assert!(!is_allowed_uri("filezilla://host"));
    }

    #[test]
    fn scheme_gate_matches_today() {
        for ok in [
            "https://a",
            "HTTP://a",
            "mailto:x@y",
            "tel:+15551234567",
            " \u{0}https://a",
        ] {
            assert!(is_allowed_uri(ok), "{ok:?}");
        }
        for bad in [
            "javascript:alert(1)",
            "\u{0}javascript:x",
            "file:///tmp/x",
            "ms-msdt:x",
            "https-evil://x",
            "zoommtg://x",
            "",
            "noscheme",
        ] {
            assert!(!is_allowed_uri(bad), "{bad:?}");
        }
    }
}
