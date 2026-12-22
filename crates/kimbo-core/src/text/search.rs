//! Search in the buffer: a query over every logical line, from the newest
//! line up.
//!
//! Each soft-wrapped run is joined once ([`logical_line`] with no row cap)
//! and searched with one compiled regex (plain text is escaped), so a match
//! can span wrapped rows and wide characters. Byte offsets map back to cells
//! through [`LogicalLine::cells`]. Zero-length matches are skipped and the
//! search stops after the line that passes the limit, so no query can run
//! away.

use std::collections::VecDeque;
use std::time::Duration;

use regex::{Regex, RegexBuilder};

use super::{anchor, line::logical_line, locate, GridPoint, TextPoint};
use crate::grid::Grid;

/// Most matches a search collects; the count shows `1000+` past it.
pub const MATCH_LIMIT: usize = 1000;

/// How long after new output an open search runs again, unless the last
/// one was slow ([`refresh_delay`]).
pub const FIND_REFRESH: Duration = Duration::from_millis(200);

/// The longest wait of [`refresh_delay`].
const SLOWEST_REFRESH: Duration = Duration::from_secs(5);

/// How long after new output an open search runs again, when the last run
/// took `last`. A search holds up drawing, so while output keeps coming it
/// may take about a tenth of the time.
pub fn refresh_delay(last: Duration) -> Duration {
    last.saturating_mul(10).clamp(FIND_REFRESH, SLOWEST_REFRESH)
}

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
    /// There are older matches that the limit left out.
    pub capped: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum FindError {
    BadPattern(String),
}

/// `query` as the pattern it stands for.
pub fn pattern(query: &FindQuery) -> Result<Regex, FindError> {
    let pattern = if query.regex {
        query.text.clone()
    } else {
        regex::escape(&query.text)
    };
    RegexBuilder::new(&pattern)
        .case_insensitive(!query.case_sensitive)
        .build()
        .map_err(|e| FindError::BadPattern(e.to_string()))
}

/// The matches of `query`, oldest first; of more than `limit`, the newest.
/// An empty query finds nothing. A pattern that does not compile is an
/// error.
pub fn find_all(
    engine: &dyn Grid,
    query: &FindQuery,
    limit: usize,
) -> Result<FindResults, FindError> {
    let mut results = FindResults::default();
    if query.text.is_empty() {
        return Ok(results);
    }
    let re = pattern(query)?;

    let oldest = -(engine.history_len() as isize);
    let mut y = engine.size().1 as isize - 1;
    let mut in_line = VecDeque::new();
    while y >= oldest && !results.capped {
        let Some(line) = logical_line(engine, y, usize::MAX) else {
            y -= 1;
            continue;
        };
        y = line.first_y - 1;
        let room = limit - results.matches.len();
        in_line.clear();
        for m in re.find_iter(&line.text).filter(|m| !m.is_empty()) {
            in_line.push_back(m.range());
            if in_line.len() > room {
                in_line.pop_front();
                results.capped = true;
            }
        }
        if in_line.is_empty() {
            continue;
        }
        // Byte offset of each char, to turn match bytes into char indices.
        let starts: Vec<usize> = line.text.char_indices().map(|(i, _)| i).collect();
        let char_at = |byte: usize| starts.partition_point(|&s| s <= byte).saturating_sub(1);
        for m in in_line.iter().rev() {
            let (a, b) = (char_at(m.start), char_at(m.end - 1));
            let (Some(&first), Some(&last)) = (line.cells.get(a), line.cells.get(b)) else {
                continue;
            };
            if let (Some(start), Some(end)) = (anchor(engine, first), anchor(engine, last)) {
                results.matches.push(Match { start, end });
            }
        }
    }
    results.matches.reverse();
    Ok(results)
}

/// The match a new query starts at, with `bottom` the last row on screen:
/// the match that starts where `previous` did (the query was only
/// refined), else the last one starting on screen or above it, else the
/// first one below. `None` without matches.
pub fn start_at(
    engine: &dyn Grid,
    results: &FindResults,
    previous: Option<Match>,
    bottom: isize,
) -> Option<usize> {
    let start = |m: &Match| locate(engine, m.start);
    let previous = previous.as_ref().and_then(start);
    let same = previous.and_then(|p| results.matches.iter().position(|m| start(m) == Some(p)));
    same.or_else(|| {
        results
            .matches
            .iter()
            .rposition(|m| start(m).is_some_and(|s| s.y <= bottom))
    })
    .or_else(|| (!results.matches.is_empty()).then_some(0))
}

/// The current match after the same query ran again over changed text:
/// `old` while it is still there, else the first match after it, else the
/// last one before it. An `old` whose row is gone from the history gives
/// the oldest match. Without an `old`, as [`start_at`].
pub fn resume_at(
    engine: &dyn Grid,
    results: &FindResults,
    old: Option<Match>,
    bottom: isize,
) -> Option<usize> {
    let Some(old) = old else {
        return start_at(engine, results, None, bottom);
    };
    let last = results.matches.len().checked_sub(1)?;
    let Some(at) = locate(engine, old.start) else {
        return Some(0);
    };
    first_at_or_after(engine, results, at).or(Some(last))
}

/// The index of the first match starting at or after `p`, or `None` when
/// every match is before it.
fn first_at_or_after(engine: &dyn Grid, results: &FindResults, p: GridPoint) -> Option<usize> {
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

/// How a find moves the current match.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FindStep {
    /// Search again and start at the previous current match, else near
    /// the bottom of what is on screen.
    Restart,
    Next,
    Prev,
}

/// What the find bar shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FindStatus {
    /// The current match's index, oldest first.
    pub current: Option<usize>,
    pub total: usize,
    /// More than [`MATCH_LIMIT`] matches exist.
    pub capped: bool,
    /// The query is a regular expression that does not compile.
    pub bad_pattern: bool,
    /// The query is empty.
    pub empty: bool,
}

impl FindStatus {
    /// The count: `1/3`, `5/1000+`, `No matches`, `Invalid pattern`,
    /// `0/0` for an empty query.
    pub fn text(&self) -> String {
        if self.bad_pattern {
            return "Invalid pattern".into();
        }
        count_text(self.current, self.total, self.capped, self.empty)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::test_term;

    fn fed(cols: u16, rows: u16, scrollback: usize, bytes: &str) -> Vec<Box<kimbo_vt::Terminal>> {
        let mut all: Vec<Box<kimbo_vt::Terminal>> =
            vec![Box::new(test_term(cols, rows, scrollback))];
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

    fn cells(e: &dyn Grid, r: &FindResults) -> Vec<((isize, u16), (isize, u16))> {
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

    /// 1,500 matches on 1,500 lines: the cap leaves out the oldest 500, so
    /// the last line is found, and the order is still oldest first.
    #[test]
    fn a_capped_search_keeps_the_newest_matches() {
        let text: String = (1..=1500).map(|i| format!("\r\nerror {i}")).collect();
        for e in fed(80, 5, 2000, &text) {
            let r = find_all(&*e, &q("error", false, false), MATCH_LIMIT).unwrap();
            assert_eq!((r.matches.len(), r.capped), (1000, true));
            let row = |m: &Match| {
                let y = locate(&*e, m.start).unwrap().y;
                logical_line(&*e, y, 0).unwrap().text
            };
            assert_eq!(row(&r.matches[0]), "error 501");
            assert_eq!(row(&r.matches[999]), "error 1500");
        }
    }

    /// The cap falls inside one wrapped line: its last matches stay, and
    /// the older line above it is left out.
    #[test]
    fn a_cap_inside_a_wrapped_line_keeps_its_end() {
        for e in fed(4, 5, 100, "x\r\nxaxaxaxaxx") {
            let r = find_all(&*e, &q("x", false, false), 3).unwrap();
            assert!(r.capped);
            assert_eq!(
                cells(&*e, &r),
                vec![((2, 2), (2, 2)), ((3, 0), (3, 0)), ((3, 1), (3, 1))]
            );
        }
    }

    /// Rows 0 to 4 hold "ab", "a", "x", "ab", "a".
    #[test]
    fn a_new_query_starts_near_the_bottom_of_the_screen() {
        for e in fed(20, 5, 100, "ab\r\na\r\nx\r\nab\r\na") {
            let find = |text| find_all(&*e, &q(text, false, false), MATCH_LIMIT).unwrap();
            let a = find("a");
            assert_eq!(start_at(&*e, &a, None, 4), Some(3), "the lowest");
            assert_eq!(start_at(&*e, &a, None, 3), Some(2), "the lowest on screen");
            assert_eq!(start_at(&*e, &a, None, 2), Some(1), "the nearest above");
            let x = find("x");
            assert_eq!(start_at(&*e, &x, None, 1), Some(0), "only one below");
            let ab = find("ab");
            let first = Some(a.matches[0]);
            assert_eq!(start_at(&*e, &ab, first, 4), Some(0), "refined in place");
            let gone = Some(a.matches[1]);
            assert_eq!(start_at(&*e, &ab, gone, 4), Some(1), "no longer a match");
            assert_eq!(start_at(&*e, &find("zz"), first, 4), None);
        }
    }

    #[test]
    fn a_repeated_query_keeps_its_place() {
        for e in fed(20, 5, 100, "ab\r\na\r\nx\r\nab\r\na") {
            let find = |text| find_all(&*e, &q(text, false, false), MATCH_LIMIT).unwrap();
            let (a, ab) = (find("a"), find("ab"));
            let old = |ix: usize| Some(a.matches[ix]);
            assert_eq!(resume_at(&*e, &a, old(1), 4), Some(1), "still there");
            assert_eq!(resume_at(&*e, &ab, old(1), 4), Some(1), "the next one");
            assert_eq!(resume_at(&*e, &ab, old(3), 4), Some(1), "the last before");
            assert_eq!(resume_at(&*e, &a, None, 3), Some(2), "none before");
            assert_eq!(resume_at(&*e, &find("zz"), old(0), 4), None);
        }
        for mut e in fed(20, 2, 2, "a\r\na\r\na\r\na") {
            let old = find_all(&*e, &q("a", false, false), MATCH_LIMIT)
                .unwrap()
                .matches[0];
            e.feed("\r\na".repeat(300).as_bytes());
            assert_eq!(locate(&*e, old.start), None, "setup: the row is gone");
            let r = find_all(&*e, &q("a", false, false), MATCH_LIMIT).unwrap();
            assert_eq!(resume_at(&*e, &r, Some(old), 1), Some(0));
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
    fn a_slow_search_waits_longer_before_the_next() {
        let ms = Duration::from_millis;
        assert_eq!(refresh_delay(ms(0)), ms(200));
        assert_eq!(refresh_delay(ms(20)), ms(200));
        assert_eq!(refresh_delay(ms(60)), ms(600));
        assert_eq!(refresh_delay(ms(3000)), ms(5000));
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
        let mut engine = test_term(80, 24, LINES);
        engine.feed(text.as_bytes());
        let e: &dyn Grid = &engine;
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

    #[test]
    fn status_text_follows_the_count_copy() {
        let s = |current, total, capped, bad_pattern, empty| FindStatus {
            current,
            total,
            capped,
            bad_pattern,
            empty,
        };
        assert_eq!(s(Some(0), 3, false, false, false).text(), "1/3");
        assert_eq!(s(Some(4), 1000, true, false, false).text(), "5/1000+");
        assert_eq!(s(None, 0, false, false, false).text(), "No matches");
        assert_eq!(s(None, 0, false, true, false).text(), "Invalid pattern");
        assert_eq!(s(None, 0, false, false, true).text(), "0/0");
    }
}
