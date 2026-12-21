//! The comment rules lint cannot check: no TODO-style markers, no divider
//! lines, no `Step N:` labels, no commented-out code and no comment after
//! code on the same line. Used by the post-edit hook on the lines an edit
//! added and by `cargo xtask comments` on every tracked Rust file.

use std::path::Path;

use crate::packages;

const MARKERS: &[&str] = &["TODO", "FIXME", "XXX", "HACK"];

/// The rule `line` breaks, if any.
pub fn finding(line: &str) -> Option<&'static str> {
    let trimmed = line.trim_start();
    let at = comment_start(line)?;
    let body = line[at..].trim_start_matches('/').trim_start_matches('!');
    let body = body.trim();
    if has_marker(body) {
        return Some("a TODO-style marker: put follow-ups in the issue tracker");
    }
    let doc = trimmed.starts_with("///") || trimmed.starts_with("//!");
    let after_code = at > line.len() - trimmed.len();
    // A `//` with no space before it is part of a URL in a string that
    // started on an earlier line, which a line scan cannot see.
    let spaced = line[..at].ends_with(char::is_whitespace);
    if after_code && spaced {
        return Some("a comment after code: put it on its own line above, or drop it");
    }
    if after_code {
        return None;
    }
    if !doc && is_divider(body) {
        return Some("a divider line");
    }
    if is_step_label(body) {
        return Some("a `Step N:` label");
    }
    if !doc && looks_like_code(body) {
        return Some("commented-out code: delete it, git keeps the history");
    }
    None
}

/// Byte offset of the `//` that starts a line comment, outside string and
/// char literals. Block comments are left alone.
fn comment_start(line: &str) -> Option<usize> {
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'/' if bytes.get(i + 1) == Some(&b'/') => return Some(i),
            b'r' if is_raw_string_start(bytes, i) => {
                let hashes = bytes[i + 1..].iter().take_while(|b| **b == b'#').count();
                let close: Vec<u8> = std::iter::once(b'"')
                    .chain(std::iter::repeat_n(b'#', hashes))
                    .collect();
                let from = i + 2 + hashes;
                i = from + find(&bytes[from..], &close)? + close.len();
            }
            b'"' => {
                i += 1;
                while i < bytes.len() && bytes[i] != b'"' {
                    i += if bytes[i] == b'\\' { 2 } else { 1 };
                }
                i += 1;
            }
            b'\'' => i += char_literal_len(bytes, i),
            _ => i += 1,
        }
    }
    None
}

fn is_raw_string_start(bytes: &[u8], i: usize) -> bool {
    let word_before = i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
    if word_before {
        return false;
    }
    let rest = &bytes[i + 1..];
    let hashes = rest.iter().take_while(|b| **b == b'#').count();
    rest.get(hashes) == Some(&b'"')
}

/// The length of a char literal at `i`, or 1 for a lifetime's quote.
fn char_literal_len(bytes: &[u8], i: usize) -> usize {
    let rest = &bytes[i + 1..];
    let len = if rest.first() == Some(&b'\\') {
        rest.iter().skip(1).position(|b| *b == b'\'').map(|p| p + 2)
    } else {
        let width = std::str::from_utf8(rest)
            .ok()
            .and_then(|s| s.chars().next())
            .map_or(1, char::len_utf8);
        (rest.get(width) == Some(&b'\'')).then_some(width)
    };
    len.map_or(1, |l| l + 2)
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// A marker opens the comment, as in `// TODO: ...`; a comment that only
/// mentions one is fine.
fn has_marker(body: &str) -> bool {
    body.split(|c: char| !c.is_ascii_alphanumeric())
        .next()
        .is_some_and(|word| MARKERS.contains(&word))
}

fn is_divider(body: &str) -> bool {
    let run = body
        .chars()
        .filter(|c| matches!(c, '-' | '=' | '*' | '#' | '~' | '_'))
        .count();
    run >= 4 && run * 2 >= body.chars().count()
}

fn is_step_label(body: &str) -> bool {
    let Some(rest) = body.strip_prefix("Step ") else {
        return false;
    };
    let digits = rest.chars().take_while(char::is_ascii_digit).count();
    digits > 0 && rest[digits..].starts_with(':')
}

fn looks_like_code(body: &str) -> bool {
    const KEYWORDS: &[&str] = &[
        "let ", "use ", "fn ", "pub ", "if ", "for ", "match ", "return ", "impl ", "struct ",
        "enum ", "mod ",
    ];
    let statement = KEYWORDS.iter().any(|k| body.starts_with(k))
        && (body.ends_with(';') || body.ends_with('{'));
    let call = body.ends_with(");")
        && body.split('(').next().is_some_and(|head| {
            head.chars()
                .all(|c| c.is_ascii_lowercase() || "_:.".contains(c))
        })
        && !body.starts_with('(');
    statement || call || body == "}"
}

/// `cargo xtask comments`: checks every tracked Rust file outside the
/// workspaces of their own. Prints each finding; false when there was one.
pub fn run(root: &Path) -> anyhow::Result<bool> {
    let files = packages::git(root, &["ls-files", "*.rs"])
        .ok_or_else(|| anyhow::anyhow!("git ls-files failed"))?;
    let mut count = 0;
    for file in files
        .lines()
        .filter(|f| !f.starts_with("tools/vt-reference/"))
    {
        let text = std::fs::read_to_string(root.join(file))?;
        for (number, line) in text.lines().enumerate() {
            if let Some(rule) = finding(line) {
                count += 1;
                println!("{file}:{}: {rule}", number + 1);
            }
        }
    }
    if count > 0 {
        println!("{count} comment(s) break the rules in AGENTS.md (Comments)");
    }
    Ok(count == 0)
}

#[cfg(test)]
mod tests {
    use super::finding;

    #[test]
    fn plain_comments_and_docs_pass() {
        for line in [
            "    // The PTY closes first, so the reader sees EOF.",
            "/// Returns the cell under `byte`.",
            "//! Module docs.",
            "let url = \"https://example.com\"; ",
            "let s = r#\"a // b\"#;",
            "let c = '/';",
            "fn f<'a>(x: &'a str) -> &'a str { x }",
            "    // for no parameters (and, as a quirk of its loop, for a list of",
        ] {
            assert_eq!(finding(line), None, "{line}");
        }
    }

    #[test]
    fn markers_are_found_in_comments_only() {
        assert!(finding("    // TODO: handle resize").is_some());
        assert!(finding("// FIXME later").is_some());
        assert_eq!(finding("let todo = \"TODO\";"), None);
        assert_eq!(finding("// a TODOS list is fine"), None);
        assert_eq!(finding("//! bans TODO-style markers"), None);
        assert!(finding("// HACK around the race").is_some());
    }

    #[test]
    fn a_comment_after_code_is_found() {
        assert!(finding("    break; // first one wins").is_some());
        assert!(finding("let x = \"a\"; // why").is_some());
        assert_eq!(finding("let x = \"// not a comment\";"), None);
        // The continuation line of a string that began on an earlier line.
        assert_eq!(finding("see https://example.com/docs\\r\\n\";"), None);
    }

    #[test]
    fn dividers_and_step_labels_are_found() {
        assert!(finding("// ----------------").is_some());
        assert!(finding("// ==== Parent ====").is_some());
        assert!(finding("/// Step 14: installs the theme").is_some());
        assert_eq!(finding("// Step back once the queue drains."), None);
        assert_eq!(finding("// a - b - c"), None);
        assert_eq!(finding("//! |-----------|-----------|"), None);
    }

    #[test]
    fn commented_out_code_is_found() {
        assert!(finding("    // let x = compute();").is_some());
        assert!(finding("// pane.resize(80, 24);").is_some());
        assert!(finding("// }").is_some());
        assert_eq!(finding("// let the reader drain first."), None);
    }
}
