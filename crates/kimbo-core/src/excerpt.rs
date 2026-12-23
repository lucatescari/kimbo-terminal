//! Places in a [`Document`]: what is selected, the text a copy of it
//! gives, what a search finds, and where all that is once the file changed.

use std::borrow::Cow;
use std::ops::Range;

use crate::document::{Document, Kind, Marker, Row, Span};
use crate::text::search::{pattern, FindError, FindQuery};

/// A byte of the text of one part of a row. A table's cells are parts of
/// their own; every other row with text has one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Place {
    pub row: usize,
    pub part: usize,
    pub at: usize,
}

/// A run of text in one part.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub row: usize,
    pub part: usize,
    pub range: Range<usize>,
}

fn joined(spans: &[Span]) -> Cow<'_, str> {
    match spans {
        [one] => Cow::Borrowed(&one.text),
        _ => Cow::Owned(spans.iter().map(|span| span.text.as_str()).collect()),
    }
}

/// The text of each part of `row`, as it is drawn. Pictures and lines have
/// none.
pub fn parts(row: &Row) -> Vec<Cow<'_, str>> {
    match &row.kind {
        Kind::Heading(_, spans) | Kind::Text(spans) => vec![joined(spans)],
        Kind::Code { text, .. } | Kind::Line { text, .. } => vec![Cow::Borrowed(text)],
        Kind::TableRow { cells, columns, .. } => cells
            .iter()
            .take(columns.len())
            .map(|cell| joined(cell))
            .collect(),
        Kind::Image { .. } | Kind::Rule => Vec::new(),
    }
}

/// The part of `text` (part `part` of row `row`) between two places.
pub fn covered(from: Place, to: Place, row: usize, part: usize, text: &str) -> Range<usize> {
    let here = (row, part);
    let start = match here.cmp(&(from.row, from.part)) {
        std::cmp::Ordering::Less => text.len(),
        std::cmp::Ordering::Equal => from.at.min(text.len()),
        std::cmp::Ordering::Greater => 0,
    };
    let end = match here.cmp(&(to.row, to.part)) {
        std::cmp::Ordering::Less => text.len(),
        std::cmp::Ordering::Equal => to.at.min(text.len()),
        std::cmp::Ordering::Greater => 0,
    };
    start..end.max(start)
}

/// The text from `from` to `to` as it is copied: paragraphs apart, list
/// items with their marks, a table's cells separated by tabs.
pub fn excerpt(document: &Document, from: Place, to: Place) -> String {
    let mut out = String::new();
    let rows = document.rows.iter().enumerate();
    for (ix, row) in rows
        .take(to.row.saturating_add(1))
        .skip(from.row)
        .filter(|(_, row)| !matches!(row.kind, Kind::Image { .. } | Kind::Rule))
    {
        let texts = parts(row);
        let first = if ix == from.row { from.part } else { 0 };
        let last = if ix == to.row {
            to.part
        } else {
            usize::MAX - 1
        };
        let line: Vec<&str> = texts
            .iter()
            .enumerate()
            .take(last + 1)
            .skip(first)
            .map(|(part, text)| {
                text.get(covered(from, to, ix, part, text))
                    .unwrap_or_default()
            })
            .collect();
        match row.kind {
            // Exactly as in the file, empty lines too.
            Kind::Line { first, .. } if ix > from.row && first => out.push('\n'),
            Kind::Line { .. } => {}
            _ if out.is_empty() => {}
            _ if follows_closely(row) => out.push('\n'),
            _ => out.push_str("\n\n"),
        }
        let whole = ix > from.row || (from.part, from.at) == (0, 0);
        if whole && from.row != to.row {
            out.push_str(&mark(row));
        }
        out.push_str(&line.join("\t"));
    }
    out
}

fn follows_closely(row: &Row) -> bool {
    let same_block = matches!(
        row.kind,
        Kind::Code { first: false, .. } | Kind::TableRow { head: false, .. }
    );
    same_block || row.tight
}

fn mark(row: &Row) -> String {
    let deeper = "  ".repeat(row.indent.saturating_sub(1));
    match row.marker {
        Some(Marker::Bullet) => format!("{deeper}- "),
        Some(Marker::Number(n)) => format!("{deeper}{n}. "),
        Some(Marker::Task(true)) => format!("{deeper}- [x] "),
        Some(Marker::Task(false)) => format!("{deeper}- [ ] "),
        None => "  ".repeat(row.indent),
    }
}

/// The word around byte `at`: letters, digits and `_`, or the one
/// character there.
pub fn word_at(text: &str, at: usize) -> Range<usize> {
    let in_word = |c: char| c.is_alphanumeric() || c == '_';
    let Some((start, c)) = text.char_indices().take_while(|(ix, _)| *ix <= at).last() else {
        return 0..0;
    };
    if !in_word(c) {
        return start..start + c.len_utf8();
    }
    let before: usize = text[..start]
        .chars()
        .rev()
        .take_while(|c| in_word(*c))
        .map(char::len_utf8)
        .sum();
    let after: usize = text[start..]
        .chars()
        .take_while(|c| in_word(*c))
        .map(char::len_utf8)
        .sum();
    start - before..start + after
}

/// The last place of `document`.
pub fn end(document: &Document) -> Place {
    let rows = document.rows.iter().enumerate().rev();
    rows.filter_map(|(row, r)| {
        let texts = parts(r);
        let at = texts.last()?.len();
        Some(Place {
            row,
            part: texts.len() - 1,
            at,
        })
    })
    .next()
    .unwrap_or_default()
}

/// What `query` finds in `document`, from the top: at most `limit`, and
/// whether there is more. A match lies in one part.
pub fn find_in(
    document: &Document,
    query: &FindQuery,
    limit: usize,
) -> Result<(Vec<Found>, bool), FindError> {
    let mut found = Vec::new();
    if query.text.is_empty() {
        return Ok((found, false));
    }
    let pattern = pattern(query)?;
    for (row, r) in document.rows.iter().enumerate() {
        for (part, text) in parts(r).iter().enumerate() {
            for m in pattern.find_iter(text).filter(|m| !m.is_empty()) {
                if found.len() == limit {
                    return Ok((found, true));
                }
                found.push(Found {
                    row,
                    part,
                    range: m.range(),
                });
            }
        }
    }
    Ok((found, false))
}

/// The rows that differ between two versions of a file: `old` became
/// `new`, the rows around them are the same.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub old: Range<usize>,
    pub new: Range<usize>,
}

impl Change {
    /// `None` when nothing differs.
    pub fn between(old: &[Row], new: &[Row]) -> Option<Self> {
        let same = old.iter().zip(new).take_while(|(a, b)| a == b).count();
        if same == old.len() && same == new.len() {
            return None;
        }
        let end = old[same..]
            .iter()
            .rev()
            .zip(new[same..].iter().rev())
            .take_while(|(a, b)| a == b)
            .count();
        Some(Self {
            old: same..old.len() - end,
            new: same..new.len() - end,
        })
    }

    /// Where row `row` of `old` is in `new`: of a changed one the same text
    /// that is closest, or else what took its place.
    pub fn follow(&self, row: usize, old: &[Row], new: &[Row]) -> usize {
        if let Some(place) = self.moved(Place {
            row,
            ..Place::default()
        }) {
            return place.row;
        }
        let same = |ix: &usize| old.get(row).is_some_and(|o| new.get(*ix) == Some(o));
        let closest = self.new.clone().filter(same);
        closest
            .min_by_key(|ix| ix.abs_diff(row))
            .unwrap_or_else(|| row.min(self.new.end.saturating_sub(1)))
    }

    /// Where `place` is now. `None` when its row changed.
    pub fn moved(&self, place: Place) -> Option<Place> {
        if place.row < self.old.start {
            return Some(place);
        }
        let past = place.row.checked_sub(self.old.end)?;
        Some(Place {
            row: self.new.end + past,
            ..place
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::parse;
    use crate::plain_text::lines;

    const TEXT: &str = "# Plan\n\nFirst **bold** line\n\n1. one\n2. two\n   - [x] done\n\n\
        | a | b |\n|---|---|\n| c | d |\n\n```\nlet x\nlet y\n```\n";

    fn place(row: usize, part: usize, at: usize) -> Place {
        Place { row, part, at }
    }

    fn query(text: &str) -> FindQuery {
        FindQuery {
            text: text.into(),
            case_sensitive: false,
            regex: false,
        }
    }

    #[test]
    fn a_copy_reads_like_the_page() {
        let doc = parse(TEXT);
        assert_eq!(
            excerpt(&doc, Place::default(), end(&doc)),
            "Plan\n\nFirst bold line\n\n1. one\n2. two\n  - [x] done\n\na\tb\nc\td\n\nlet x\nlet y"
        );
        assert_eq!(excerpt(&doc, place(1, 0, 6), place(1, 0, 10)), "bold");
        assert_eq!(
            excerpt(&doc, place(1, 0, 11), place(2, 0, 2)),
            "line\n\n1. on",
            "a mark belongs to an item copied from its start"
        );
        assert_eq!(excerpt(&doc, place(2, 0, 0), place(2, 0, 3)), "one");
        assert_eq!(excerpt(&doc, place(5, 1, 0), place(6, 0, 1)), "b\nc");
    }

    #[test]
    fn a_place_inside_a_character_copies_nothing_and_does_not_panic() {
        let doc = parse("grün\n");
        assert_eq!(excerpt(&doc, place(0, 0, 3), place(0, 0, 4)), "");
        assert_eq!(excerpt(&doc, place(0, 0, 0), place(9, 3, 99)), "grün");
    }

    #[test]
    fn a_word_ends_at_anything_else() {
        assert_eq!(word_at("ein grün_es Haus", 5), 4..12);
        assert_eq!(word_at("a (b)", 2), 2..3);
        assert_eq!(word_at("ab", 2), 0..2, "past the end is the last word");
        assert_eq!(word_at("", 0), 0..0);
    }

    #[test]
    fn a_search_reads_every_part_across_marks() {
        let doc = parse(TEXT);
        let (found, more) = find_in(&doc, &query("BOLD LINE"), 10).unwrap();
        assert_eq!(
            found,
            [Found {
                row: 1,
                part: 0,
                range: 6..15
            }]
        );
        assert!(!more);
        let (found, more) = find_in(&doc, &query("let"), 1).unwrap();
        assert_eq!((found.len(), more), (1, true));
        assert_eq!(find_in(&doc, &query("d"), 10).unwrap().0.last(), {
            Some(&Found {
                row: 6,
                part: 1,
                range: 0..1,
            })
        });
        let bad = FindQuery {
            regex: true,
            ..query("(")
        };
        assert!(find_in(&doc, &bad, 10).is_err());
    }

    #[test]
    fn a_place_follows_its_row() {
        let old = parse("a\n\nb\n\nc\n").rows;
        let new = parse("a\n\nx\n\ny\n\nc\n").rows;
        let change = Change::between(&old, &new).unwrap();
        assert_eq!(
            change,
            Change {
                old: 1..2,
                new: 1..3
            }
        );
        assert_eq!(change.moved(place(0, 0, 1)), Some(place(0, 0, 1)));
        assert_eq!(change.moved(place(1, 0, 0)), None);
        assert_eq!(change.moved(place(2, 0, 1)), Some(place(3, 0, 1)));
        assert_eq!(change.follow(2, &old, &new), 3);
        assert_eq!(change.follow(1, &old, &new), 1, "what took its place");
        assert_eq!(Change::between(&old, &old), None);
        let more = parse("a\n\nb\n\nc\n\nd\n").rows;
        let grown = Change::between(&old, &more).unwrap();
        assert_eq!(grown.moved(place(2, 0, 0)), Some(place(2, 0, 0)));
    }

    /// Two edits far apart leave what is between them where it is.
    #[test]
    fn a_line_between_two_edits_is_found_again() {
        let old = lines("a\nb\nc\nd\ne\n").rows;
        let new = lines("A\nnew\nb\nc\nd\nE\n").rows;
        let change = Change::between(&old, &new).unwrap();
        assert_eq!(change.moved(place(2, 0, 0)), None);
        assert_eq!(change.follow(2, &old, &new), 3);
        let cut = lines("A\n").rows;
        let change = Change::between(&old, &cut).unwrap();
        assert_eq!(change.follow(3, &old, &cut), 0);
    }

    #[test]
    fn lines_are_copied_as_they_are_in_the_file() {
        let long = "x".repeat(crate::document::MAX_TEXT + 5);
        let text = format!("\n\n\ta = 1\n\n{long}\nb");
        let file = lines(&text);
        assert_eq!(excerpt(&file, Place::default(), end(&file)), text);
    }
}
