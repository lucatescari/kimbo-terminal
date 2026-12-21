//! Search in the buffer: a query over every logical line, oldest first.
//!
//! Each soft-wrapped run is joined once ([`logical_line`] with no row cap)
//! and searched with one compiled regex (plain text is escaped), so a match
//! can span wrapped rows and wide characters. Byte offsets map back to cells
//! through [`LogicalLine::cells`]. Zero-length matches are skipped and the
//! search stops at the limit, so no query can run away.

use regex::RegexBuilder;

use super::{anchor, line::logical_line, locate, GridPoint, TextPoint};
use crate::engine::TerminalEngine;

/// Most matches a search collects; the count shows `1000+` past it.
pub const MATCH_LIMIT: usize = 1000;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FindQuery {
    pub text: String,
    pub case_sensitive: bool,
    pub regex: bool,
}

/// A match from its first cell to its last, both included.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Match {
    pub start: TextPoint,
    pub end: TextPoint,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct FindResults {
    /// Oldest first.
    pub matches: Vec<Match>,
    /// The search stopped at the limit; there may be more.
    pub capped: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum FindError {
    BadPattern(String),
}

/// Every match of `query`, oldest first, at most `limit`. An empty query
/// finds nothing. A pattern that does not compile is an error.
pub fn find_all(
    engine: &dyn TerminalEngine,
    query: &FindQuery,
    limit: usize,
) -> Result<FindResults, FindError> {
    let mut results = FindResults::default();
    if query.text.is_empty() {
        return Ok(results);
    }
    let pattern = if query.regex {
        query.text.clone()
    } else {
        regex::escape(&query.text)
    };
    let re = RegexBuilder::new(&pattern)
        .case_insensitive(!query.case_sensitive)
        .build()
        .map_err(|e| FindError::BadPattern(e.to_string()))?;

    let mut y = -(engine.history_len() as isize);
    let bottom = engine.size().1 as isize - 1;
    while y <= bottom {
        let Some(line) = logical_line(engine, y, usize::MAX) else {
            y += 1;
            continue;
        };
        y = line.last_y + 1;
        // Byte offset of each char, to turn match bytes into char indices.
        let starts: Vec<usize> = line.text.char_indices().map(|(i, _)| i).collect();
        let char_at = |byte: usize| starts.partition_point(|&s| s <= byte).saturating_sub(1);
        for m in re.find_iter(&line.text) {
            if m.is_empty() {
                continue;
            }
            if results.matches.len() >= limit {
                results.capped = true;
                return Ok(results);
            }
            let (a, b) = (char_at(m.start()), char_at(m.end() - 1));
            let (Some(&first), Some(&last)) = (line.cells.get(a), line.cells.get(b)) else {
                continue;
            };
            if let (Some(start), Some(end)) = (anchor(engine, first), anchor(engine, last)) {
                results.matches.push(Match { start, end });
            }
        }
    }
    Ok(results)
}

/// The index of the first match starting at or after `p`, or `None` when
/// every match is before it.
pub fn first_at_or_after(
    engine: &dyn TerminalEngine,
    results: &FindResults,
    p: GridPoint,
) -> Option<usize> {
    results
        .matches
        .iter()
        .position(|m| locate(engine, m.start).is_some_and(|s| s >= p))
}

/// The next or previous index, wrapping. With no current match, forward
/// gives the first and backward the last. `None` when there are no matches.
pub fn step(current: Option<usize>, total: usize, forward: bool) -> Option<usize> {
    if total == 0 {
        return None;
    }
    Some(match (current, forward) {
        (None, true) => 0,
        (None, false) => total - 1,
        (Some(c), true) => (c + 1) % total,
        (Some(c), false) => (c + total - 1) % total,
    })
}

/// The count shown in the find bar: `1/11`, `5/1000+`, `No matches`, and
/// `0/0` for an empty query.
pub fn count_text(current: Option<usize>, total: usize, capped: bool, query_empty: bool) -> String {
    if query_empty {
        return "0/0".into();
    }
    if total == 0 {
        return "No matches".into();
    }
    format!(
        "{}/{total}{}",
        current.map_or(0, |c| c + 1),
        if capped { "+" } else { "" }
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::KimboVtEngine;

    fn fed(cols: u16, rows: u16, scrollback: usize, bytes: &str) -> Vec<Box<dyn TerminalEngine>> {
        #[allow(
            unused_mut,
            reason = "pushed to only with the engine-alacritty feature"
        )]
        let mut all: Vec<Box<dyn TerminalEngine>> =
            vec![Box::new(KimboVtEngine::new(cols, rows, scrollback))];
        #[cfg(feature = "engine-alacritty")]
        all.push(Box::new(crate::engine::AlacrittyEngine::new(
            cols, rows, scrollback,
        )));
        for e in &mut all {
            e.feed(bytes.as_bytes());
        }
        all
    }

    fn q(text: &str, case_sensitive: bool, regex: bool) -> FindQuery {
        FindQuery {
            text: text.into(),
            case_sensitive,
            regex,
        }
    }

    fn cells(e: &dyn TerminalEngine, r: &FindResults) -> Vec<((isize, u16), (isize, u16))> {
        r.matches
            .iter()
            .map(|m| {
                let (s, t) = (locate(e, m.start).unwrap(), locate(e, m.end).unwrap());
                ((s.y, s.col), (t.y, t.col))
            })
            .collect()
    }

    #[test]
    fn plain_search_ignores_case_by_default() {
        for e in fed(20, 5, 100, "Feat a\r\nfeat b\r\nFEAT") {
            let r = find_all(&*e, &q("feat", false, false), MATCH_LIMIT).unwrap();
            assert_eq!(
                cells(&*e, &r),
                vec![((0, 0), (0, 3)), ((1, 0), (1, 3)), ((2, 0), (2, 3))]
            );
            let r = find_all(&*e, &q("feat", true, false), MATCH_LIMIT).unwrap();
            assert_eq!(cells(&*e, &r), vec![((1, 0), (1, 3))]);
        }
    }

    #[test]
    fn regex_search_maps_to_cells() {
        for e in fed(20, 5, 100, "a1 b22") {
            let r = find_all(&*e, &q(r"\d+", false, true), MATCH_LIMIT).unwrap();
            assert_eq!(cells(&*e, &r), vec![((0, 1), (0, 1)), ((0, 4), (0, 5))]);
        }
    }

    #[test]
    fn matches_span_wraps_and_wide_chars() {
        for e in fed(6, 5, 100, "xx日本語yy") {
            let r = find_all(&*e, &q("本語y", false, false), MATCH_LIMIT).unwrap();
            assert_eq!(cells(&*e, &r), vec![((0, 4), (1, 2))]);
        }
    }

    #[test]
    fn matches_in_history_and_screen() {
        let text: String = (0..30).map(|i| format!("n {i}\r\n")).collect();
        for e in fed(80, 5, 100, &text) {
            assert!(e.history_len() > 0);
            let r = find_all(&*e, &q("n 2", false, false), MATCH_LIMIT).unwrap();
            assert_eq!(r.matches.len(), 11);
            assert!(!r.capped);
            let first = locate(&*e, r.matches[0].start).unwrap();
            assert!(first.y < 0, "first match is in history");
            let ys: Vec<isize> = cells(&*e, &r).iter().map(|c| c.0 .0).collect();
            assert!(ys.windows(2).all(|w| w[0] < w[1]), "oldest first");
        }
    }

    #[test]
    fn pathological_queries_are_bounded() {
        let a = "a".repeat(3000);
        for e in fed(80, 5, 100, &a) {
            let r = find_all(&*e, &q(".", false, true), MATCH_LIMIT).unwrap();
            assert_eq!((r.matches.len(), r.capped), (1000, true));
            let r = find_all(&*e, &q("^", false, true), MATCH_LIMIT).unwrap();
            assert_eq!((r.matches.len(), r.capped), (0, false));
            assert!(matches!(
                find_all(&*e, &q("(", false, true), MATCH_LIMIT),
                Err(FindError::BadPattern(_))
            ));
            let r = find_all(&*e, &q("", false, false), MATCH_LIMIT).unwrap();
            assert_eq!(r, FindResults::default());
        }
        // 1200 matches on one 2000 column line; exactly 1000 would not be capped.
        for e in fed(2000, 5, 100, &"abb".repeat(600)) {
            let r = find_all(&*e, &q("b", false, false), MATCH_LIMIT).unwrap();
            assert_eq!((r.matches.len(), r.capped), (1000, true));
            // Exactly the limit is not capped.
            let r = find_all(&*e, &q("a", false, false), MATCH_LIMIT).unwrap();
            assert_eq!((r.matches.len(), r.capped), (600, false));
            let r = find_all(&*e, &q("b", false, false), 1200).unwrap();
            assert_eq!((r.matches.len(), r.capped), (1200, false));
        }
    }

    #[test]
    fn first_at_or_after_and_step_wrap() {
        for e in fed(20, 5, 100, "x\r\nx\r\nx") {
            let r = find_all(&*e, &q("x", false, false), MATCH_LIMIT).unwrap();
            assert_eq!(r.matches.len(), 3);
            let after_first = GridPoint { y: 0, col: 1 };
            assert_eq!(first_at_or_after(&*e, &r, after_first), Some(1));
            assert_eq!(
                first_at_or_after(&*e, &r, GridPoint { y: 0, col: 0 }),
                Some(0)
            );
            assert_eq!(first_at_or_after(&*e, &r, GridPoint { y: 2, col: 1 }), None);
        }
        assert_eq!(step(Some(2), 3, true), Some(0));
        assert_eq!(step(Some(0), 3, false), Some(2));
        assert_eq!(step(None, 3, false), Some(2));
        assert_eq!(step(None, 3, true), Some(0));
        assert_eq!(step(None, 0, true), None);
    }

    #[test]
    fn count_text_formats() {
        assert_eq!(count_text(Some(0), 11, false, false), "1/11");
        assert_eq!(count_text(None, 0, false, false), "No matches");
        assert_eq!(count_text(Some(4), 1000, true, false), "5/1000+");
        assert_eq!(count_text(None, 0, false, true), "0/0");
    }

    /// Review Focus 2: a full 10,000 row scrollback at 80 x 24, filled with
    /// lines of 20 to 159 chars where every seventh is a wide char (the
    /// bench's line lengths and a CJK share). A query capped at the limit
    /// and one that matches nothing (so every line is read) each finish
    /// in under 30 ms, every one of 3 runs. Release build only:
    /// `cargo test --release --lib text::search::tests::find_all_full_scrollback_timing -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn find_all_full_scrollback_timing() {
        const LINES: usize = 10_000;
        let letters: Vec<char> = "abcdefghijklmnopqrstuvwxy".chars().collect();
        let mut text = String::new();
        let mut k = 0usize;
        for i in 0..LINES {
            let len = 20 + (i * 37) % 140;
            for j in 0..len {
                if j % 7 == 6 {
                    text.push('語');
                } else {
                    text.push(letters[k % letters.len()]);
                    k += 1;
                }
            }
            text.push_str("\r\n");
        }
        let mut engine = KimboVtEngine::new(80, 24, LINES);
        engine.feed(text.as_bytes());
        let e: &dyn TerminalEngine = &engine;
        assert_eq!(e.history_len(), LINES, "the scrollback is full");

        for (query, want) in [("e", (MATCH_LIMIT, true)), ("zzzz", (0, false))] {
            let mut worst = std::time::Duration::ZERO;
            for _ in 0..3 {
                let started = std::time::Instant::now();
                let r = find_all(e, &q(query, false, false), MATCH_LIMIT).unwrap();
                worst = worst.max(started.elapsed());
                assert_eq!((r.matches.len(), r.capped), want, "{query:?}");
            }
            println!("find_all({query:?}) over {LINES} rows: worst of 3 {worst:?}");
            assert!(
                worst < std::time::Duration::from_millis(30),
                "find_all({query:?}) took {worst:?}, bar 30 ms"
            );
        }
    }
}
