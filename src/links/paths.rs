//! Pure file-path detection for terminal lines. Permissive on purpose: any
//! token containing a "/" is a candidate, as is a slash-free token shaped
//! like a filename. Whether a candidate becomes a link is decided by an
//! on-disk existence check elsewhere.

use std::sync::OnceLock;

use regex::Regex;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathCandidate {
    /// Path text without surrounding punctuation or a location behind it
    /// (`:12`, `:12:5`, `:12-20`, `#L12`, `#L12-L20`).
    pub raw: String,
    /// Char index of the first char of `raw` in the line.
    pub start: usize,
    /// Char index just past the last char of `raw`.
    pub end: usize,
    /// `raw` is a filename with no folder ("shot.png").
    pub bare: bool,
    /// The line named behind it.
    pub line: Option<u32>,
}

const LEADING: [char; 7] = ['(', '[', '{', '<', '\'', '"', '`'];
const TRAILING: [char; 11] = [')', ']', '}', '>', '\'', '"', '`', ',', ';', '.', ':'];

fn location_suffix() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?::[0-9]+(?:[:-][0-9]+)?|#L[0-9]+(?:-L?[0-9]+)?)$").expect("suffix regex")
    })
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

/// Box-drawing and block characters: a frame around text is no part of it.
fn is_frame(c: char) -> bool {
    matches!(c, '\u{2500}'..='\u{259f}')
}

fn separates(c: char) -> bool {
    c.is_whitespace() || is_frame(c)
}

/// `row` with a space for every character of a frame, so a path inside a
/// box starts and ends like one outside.
pub(super) fn without_frame(row: &str) -> String {
    row.chars()
        .map(|c| if is_frame(c) { ' ' } else { c })
        .collect()
}

/// The char indices in the token `raw` where a path may start behind
/// something glued to its front: `Update(src/a.rs`, `plan](docs/plan.md`,
/// `--config=a/b.toml`, `@docs/plan.md` and git's `a/src/x.rs`.
fn inner_starts(raw: &[char]) -> Vec<usize> {
    let mut starts: Vec<usize> = raw
        .iter()
        .enumerate()
        .filter(|(_, c)| matches!(c, '(' | '[' | ']' | '=' | '"' | '\'' | '`'))
        .map(|(at, _)| at + 1)
        .collect();
    let front = starts.last().copied().unwrap_or(0);
    match raw.get(front..) {
        Some(['@', ..]) => starts.push(front + 1),
        Some(['a' | 'b', '/', ..]) => starts.push(front + 2),
        _ => {}
    }
    starts.retain(|at| *at > 0 && *at < raw.len());
    starts
}

/// The path-like tokens in `line`, each with the char span of the path
/// part. A token with something glued to its front comes whole first, then
/// without it: the first one that exists is meant.
pub fn detect_paths(line: &str) -> Vec<PathCandidate> {
    let chars: Vec<char> = line.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if separates(chars[i]) {
            i += 1;
            continue;
        }
        let mut start = i;
        let mut end = i;
        while end < chars.len() && !separates(chars[end]) {
            end += 1;
        }
        i = end;

        while start < end && LEADING.contains(&chars[start]) {
            start += 1;
        }
        let mut line = None;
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
                line = first_number(m.as_str());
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
        out.extend(candidate(raw, start, end, line));
        for at in inner_starts(&chars[start..end]) {
            let from = start + at;
            if end - from >= 2 {
                out.extend(candidate(
                    chars[from..end].iter().collect(),
                    from,
                    end,
                    line,
                ));
            }
        }
    }
    out
}

fn first_number(suffix: &str) -> Option<u32> {
    let digits = suffix.trim_start_matches(|c: char| !c.is_ascii_digit());
    let end = digits.find(|c: char| !c.is_ascii_digit());
    digits[..end.unwrap_or(digits.len())].parse().ok()
}

/// `raw` without the location behind it, and the line that names, as a
/// compiler or Claude writes it.
pub fn split_location(raw: &str) -> (&str, Option<u32>) {
    match location_suffix().find(raw) {
        Some(m) => (&raw[..m.start()], first_number(m.as_str())),
        None => (raw, None),
    }
}

fn candidate(raw: String, start: usize, end: usize, line: Option<u32>) -> Option<PathCandidate> {
    let bare = !raw.contains('/');
    let path_like = if bare {
        is_bare_filename(&raw)
    } else {
        is_nameable(&raw)
    };
    path_like.then_some(PathCandidate {
        raw,
        start,
        end,
        bare,
        line,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The rows as Claude Code 2.1.355 prints them.
    #[test]
    fn finds_the_path_in_a_claude_code_tool_row() {
        for (line, want) in [
            ("\u{23fa} Update(src/main.rs)", "src/main.rs"),
            ("\u{23fa} Read(README.md)", "README.md"),
            ("\u{23fa} Write(~/notes/a b.md)", "~/notes/a"),
        ] {
            let got = detect_paths(line);
            let c = got.iter().find(|c| c.raw == want);
            let c = c.unwrap_or_else(|| panic!("{line}: {got:?}"));
            assert_eq!(slice(line, c), want);
        }
    }

    #[test]
    fn finds_a_path_behind_what_is_glued_to_it() {
        for (line, want) in [
            ("see [the plan](docs/plan.md).", "docs/plan.md"),
            ("read @docs/plan.md first", "docs/plan.md"),
            ("run --config=conf/x.toml", "conf/x.toml"),
            ("--- a/src/x.rs", "src/x.rs"),
            ("+++ b/src/x.rs", "src/x.rs"),
        ] {
            assert!(
                raws(line).contains(&want.to_string()),
                "{line}: {:?}",
                raws(line)
            );
        }
    }

    /// `a/x.rs` may be a real folder `a`, `f(1)/x.rs` a real file name.
    #[test]
    fn the_whole_token_comes_before_a_part_of_it() {
        assert_eq!(raws("a/x.rs"), ["a/x.rs", "x.rs"]);
        assert_eq!(raws("dir(1)/x.rs")[0], "dir(1)/x.rs");
    }

    #[test]
    fn strips_line_ranges_and_line_anchors() {
        for line in [
            "src/a.rs:10-20",
            "src/a.rs#L10",
            "src/a.rs#L10-L20",
            "src/a.rs#L10-20",
        ] {
            assert_eq!(raws(line), ["src/a.rs"], "{line}");
            assert_eq!(detect_paths(line)[0].line, Some(10), "{line}");
        }
    }

    #[test]
    fn a_frame_is_no_part_of_a_path() {
        let line = "\u{2502}src/main.rs\u{2502} \u{256d}\u{2500}/tmp/a.txt\u{2500}\u{256e}";
        let got = detect_paths(line);
        assert_eq!(raws(line), ["src/main.rs", "/tmp/a.txt"]);
        assert_eq!(slice(line, &got[0]), "src/main.rs");
    }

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
