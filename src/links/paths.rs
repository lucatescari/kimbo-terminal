//! Pure file-path detection for terminal lines. Permissive on purpose: any
//! token containing a "/" is a candidate, as is a slash-free token shaped
//! like a filename. Whether a candidate becomes a link is decided by an
//! on-disk existence check elsewhere.

use std::sync::OnceLock;

use regex::Regex;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathCandidate {
    /// Path text without surrounding punctuation or a `:line[:col]` suffix.
    pub raw: String,
    /// Char index of the first char of `raw` in the line.
    pub start: usize,
    /// Char index just past the last char of `raw`.
    pub end: usize,
    /// `raw` is a filename with no folder ("shot.png").
    pub bare: bool,
}

const LEADING: [char; 7] = ['(', '[', '{', '<', '\'', '"', '`'];
const TRAILING: [char; 11] = [')', ']', '}', '>', '\'', '"', '`', ',', ';', '.', ':'];

fn location_suffix() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r":[0-9]+(:[0-9]+)?$").expect("suffix regex"))
}

fn bare_filename() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^(?:[\p{L}\p{N}_@+~-][\p{L}\p{N}._@+~-]*)?\.\p{L}[\p{L}\p{N}_-]*$")
            .expect("bare filename regex")
    })
}

/// Whether a token names something rather than being only separators.
fn is_nameable(raw: &str) -> bool {
    raw.chars().any(|c| c != '/' && c != '.')
}

fn is_bare_filename(raw: &str) -> bool {
    raw.chars().count() >= 4 && bare_filename().is_match(raw)
}

/// Every path-like token in `line`, with the char span of the path part.
pub fn detect_paths(line: &str) -> Vec<PathCandidate> {
    let chars: Vec<char> = line.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i].is_whitespace() {
            i += 1;
            continue;
        }
        let mut start = i;
        let mut end = i;
        while end < chars.len() && !chars[end].is_whitespace() {
            end += 1;
        }
        i = end;

        while start < end && LEADING.contains(&chars[start]) {
            start += 1;
        }
        let mut changed = true;
        while changed && start < end {
            changed = false;
            while end > start && TRAILING.contains(&chars[end - 1]) {
                end -= 1;
                changed = true;
            }
            let s: String = chars[start..end].iter().collect();
            if let Some(m) = location_suffix().find(&s) {
                // ASCII, so bytes are chars
                end -= m.as_str().len();
                changed = true;
            }
        }

        if end - start < 2 {
            continue;
        }
        let raw: String = chars[start..end].iter().collect();
        if raw.contains("://") {
            // a URL, owned by url detection and OSC 8
            continue;
        }
        if !raw.contains('/') {
            if is_bare_filename(&raw) {
                out.push(PathCandidate {
                    raw,
                    start,
                    end,
                    bare: true,
                });
            }
            continue;
        }
        if !is_nameable(&raw) {
            continue;
        }

        // A tag glued to the front ("[image]/abs/shot.png") never resolves;
        // also offer the inner path.
        let rc: Vec<char> = raw.chars().collect();
        let first_slash = rc.iter().position(|&c| c == '/').unwrap_or(0);
        let tag_end = rc[..first_slash].iter().rposition(|&c| c == ']');
        out.push(PathCandidate {
            raw: raw.clone(),
            start,
            end,
            bare: false,
        });
        if let Some(t) = tag_end {
            if t > 0 && end - (start + t + 1) >= 2 {
                let inner: String = rc[t + 1..].iter().collect();
                if is_nameable(&inner) {
                    out.push(PathCandidate {
                        raw: inner,
                        start: start + t + 1,
                        end,
                        bare: false,
                    });
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slice(line: &str, c: &PathCandidate) -> String {
        line.chars().skip(c.start).take(c.end - c.start).collect()
    }

    fn raws(line: &str) -> Vec<String> {
        detect_paths(line).into_iter().map(|c| c.raw).collect()
    }

    #[test]
    fn detects_an_absolute_path_and_reports_exact_columns() {
        let line = "see /Users/luca/file.txt here";
        let c = &detect_paths(line)[0];
        assert_eq!(c.raw, "/Users/luca/file.txt");
        assert_eq!(slice(line, c), "/Users/luca/file.txt");
    }

    #[test]
    fn detects_a_home_path() {
        assert_eq!(
            detect_paths("~/Documents/notes.md")[0].raw,
            "~/Documents/notes.md"
        );
    }

    #[test]
    fn detects_a_bare_relative_path_claude_code_style() {
        assert_eq!(
            detect_paths("edited src-ui/settings.ts ok")[0].raw,
            "src-ui/settings.ts"
        );
    }

    #[test]
    fn detects_dot_and_dotdot_relative_paths() {
        assert_eq!(detect_paths("./a/b.ts")[0].raw, "./a/b.ts");
        assert_eq!(detect_paths("../x/y.rs")[0].raw, "../x/y.rs");
    }

    #[test]
    fn strips_a_trailing_line_suffix_but_keeps_the_path_columns() {
        let line = "at src-ui/settings.ts:10 now";
        let c = &detect_paths(line)[0];
        assert_eq!(c.raw, "src-ui/settings.ts");
        assert_eq!(slice(line, c), "src-ui/settings.ts");
    }

    #[test]
    fn strips_a_trailing_line_col_suffix() {
        assert_eq!(detect_paths("file a/b/c.ts:120:8 x")[0].raw, "a/b/c.ts");
    }

    #[test]
    fn strips_surrounding_parens_brackets_and_quotes() {
        assert_eq!(detect_paths("(./foo/bar.rs)")[0].raw, "./foo/bar.rs");
        assert_eq!(detect_paths("[/etc/hosts]")[0].raw, "/etc/hosts");
    }

    #[test]
    fn only_sees_up_to_the_first_space() {
        assert_eq!(raws("\"/a/b c\""), ["/a/b"]);
    }

    #[test]
    fn strips_a_trailing_sentence_period() {
        assert_eq!(detect_paths("open /a/b/c.ts.")[0].raw, "/a/b/c.ts");
    }

    #[test]
    fn excludes_urls() {
        assert!(detect_paths("https://example.com/path").is_empty());
        assert!(detect_paths("file:///Users/x/y").is_empty());
    }

    #[test]
    fn ignores_tokens_with_no_slash() {
        assert!(detect_paths("just a plain word e.g. v1.2.3").is_empty());
    }

    #[test]
    fn detects_a_bare_filename_with_an_extension_and_marks_it_as_bare() {
        let line = "1. streifen-1-widerruf.png: the cancellation policy.";
        let got = detect_paths(line);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].raw, "streifen-1-widerruf.png");
        assert!(got[0].bare);
        assert_eq!(slice(line, &got[0]), "streifen-1-widerruf.png");
    }

    #[test]
    fn does_not_mark_a_path_with_a_slash_as_bare() {
        let c = &detect_paths("see src-ui/theme.ts here")[0];
        assert_eq!(c.raw, "src-ui/theme.ts");
        assert!(!c.bare);
    }

    #[test]
    fn strips_a_line_suffix_from_a_bare_filename() {
        let c = &detect_paths("error in watcher.rs:20:9")[0];
        assert_eq!(c.raw, "watcher.rs");
        assert!(c.bare);
    }

    #[test]
    fn detects_bare_filenames_with_umlauts_and_with_several_dots() {
        assert_eq!(
            raws("Übersicht-März.pdf and archive.tar.gz"),
            ["Übersicht-März.pdf", "archive.tar.gz"]
        );
    }

    #[test]
    fn detects_a_bare_dotfile() {
        assert_eq!(raws("edit .gitignore now"), [".gitignore"]);
    }

    #[test]
    fn ignores_prose_numbers_and_versions_that_only_look_dotted() {
        assert!(
            detect_paths("Costs 3.50 in v1.2.8-unstable.2, i.e. nothing. Done... ok.").is_empty()
        );
    }

    #[test]
    fn detects_multiple_paths_on_one_line_with_correct_columns() {
        let line = "cp /a/one.txt /b/two.txt";
        let got = detect_paths(line);
        assert_eq!(
            got.iter().map(|c| c.raw.as_str()).collect::<Vec<_>>(),
            ["/a/one.txt", "/b/two.txt"]
        );
        for c in &got {
            assert_eq!(slice(line, c), c.raw);
        }
    }

    #[test]
    fn returns_nothing_for_an_empty_or_whitespace_line() {
        assert!(detect_paths("").is_empty());
        assert!(detect_paths("   \t ").is_empty());
    }

    #[test]
    fn recovers_the_path_when_a_bracketed_tag_is_glued_to_its_front() {
        let line = "  \u{203a} [image]/tmp/shot.png";
        let got = detect_paths(line);
        let inner = got
            .iter()
            .find(|c| c.raw == "/tmp/shot.png")
            .expect("inner");
        assert_eq!(slice(line, inner), "/tmp/shot.png");
    }

    #[test]
    fn keeps_a_fully_bracketed_path_as_a_single_candidate() {
        assert_eq!(raws("[/etc/hosts]"), ["/etc/hosts"]);
    }

    #[test]
    fn ignores_a_slash_run_reached_through_a_bracket() {
        assert!(!raws("arr[i]// increment").contains(&"//".to_string()));
        assert!(!raws("matrix[0][1]// note").contains(&"//".to_string()));
    }

    #[test]
    fn ignores_tokens_that_are_only_slashes_and_dots() {
        for line in ["s/./x/ is sed", "./", "// c", "arr[i]//"] {
            for c in detect_paths(line) {
                assert!(
                    c.raw.chars().any(|ch| ch != '/' && ch != '.'),
                    "{line:?} {c:?}"
                );
            }
        }
    }

    #[test]
    fn ignores_a_token_made_only_of_slashes() {
        assert!(detect_paths("// a comment").is_empty());
        assert!(detect_paths("///").is_empty());
        assert!(detect_paths("a // b").is_empty());
    }

    #[test]
    fn char_indices_survive_non_ascii() {
        let c = &detect_paths("é ~/a.txt")[0];
        assert_eq!((c.start, c.end), (2, 9));
    }
}
