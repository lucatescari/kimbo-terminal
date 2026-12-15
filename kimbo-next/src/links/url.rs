//! Web URL detection, the same rule the xterm web-links addon applies today:
//! a regex match is a link only when it parses as a URL and its text starts
//! with the parsed `scheme://[userinfo@]host`.

use std::ops::Range;
use std::sync::OnceLock;

use regex::Regex;

/// The most chars of a wrapped run read around the pointer (as the addon's
/// `_getWindowedLineStrings`).
pub const URL_WINDOW: usize = 2048;

fn url_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(https?|HTTPS?):[/]{2}[^\s"'!*(){}|\\\^<>`]*[^\s"':,.!?{}|\\\^~\[\]`()<>]"#)
            .expect("url regex")
    })
}

/// The addon's `isUrl`.
fn is_url(text: &str) -> bool {
    let Ok(url) = ::url::Url::parse(text) else {
        return false;
    };
    let mut host = url.host_str().unwrap_or("").to_string();
    if let Some(port) = url.port() {
        host = format!("{host}:{port}");
    }
    let base = match (url.password(), url.username()) {
        (Some(p), u) if !u.is_empty() && !p.is_empty() => {
            format!("{}://{}:{}@{}", url.scheme(), u, p, host)
        }
        (_, u) if !u.is_empty() => format!("{}://{}@{}", url.scheme(), u, host),
        _ => format!("{}://{}", url.scheme(), host),
    };
    text.to_lowercase().starts_with(&base.to_lowercase())
}

/// Every URL in `text`, as char-index ranges.
pub fn find_urls(text: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut chars_before = 0usize;
    let mut last_byte = 0usize;
    for m in url_regex().find_iter(text) {
        if !is_url(m.as_str()) {
            continue;
        }
        chars_before += text[last_byte..m.start()].chars().count();
        let len = m.as_str().chars().count();
        out.push(chars_before..chars_before + len);
        chars_before += len;
        last_byte = m.end();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(text: &str) -> Vec<String> {
        find_urls(text)
            .into_iter()
            .map(|r| text.chars().skip(r.start).take(r.len()).collect())
            .collect()
    }

    #[test]
    fn urls_follow_web_links_rules() {
        assert_eq!(
            found("see https://example.com/a?b=1."),
            ["https://example.com/a?b=1"]
        );
        assert_eq!(found("(https://x.org/p)"), ["https://x.org/p"]);
        assert_eq!(found("HTTPS://A.B/c"), ["HTTPS://A.B/c"]);
        assert!(found("http://").is_empty());
        assert!(found("ftp://x").is_empty());
        assert_eq!(found("https://exa mple.com"), ["https://exa"]);
    }

    #[test]
    fn char_indices_survive_non_ascii() {
        assert_eq!(find_urls("日 https://a.b"), vec![2..13]);
    }

    #[test]
    fn two_urls_on_one_line() {
        assert_eq!(
            found("é http://a.b/x and https://c.d"),
            ["http://a.b/x", "https://c.d"]
        );
    }

    #[test]
    fn window_is_2048() {
        assert_eq!(URL_WINDOW, 2048);
    }
}
