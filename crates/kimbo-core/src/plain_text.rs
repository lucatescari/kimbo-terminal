//! A text file that is not Markdown as a [`Document`]: one row per line,
//! as it is written.

use crate::document::{Document, Kind, Row, MAX_ROWS, MAX_TEXT};
use crate::names::is_bidi_control;

/// The text in `bytes`. `None` for a file that is not UTF-8 text.
pub fn decode(bytes: Vec<u8>) -> Option<String> {
    String::from_utf8(bytes)
        .ok()
        .filter(|text| !text.contains('\0'))
}

/// `text` line by line. A character that could hide or reorder what a line
/// says shows as a sign of its own.
pub fn lines(text: &str) -> Document {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut document = Document::default();
    for (number, line) in (1..).zip(text.lines()) {
        let mut rest = line;
        let mut first = true;
        while first || !rest.is_empty() {
            if document.rows.len() == MAX_ROWS {
                document.truncated = true;
                return document;
            }
            let (piece, after) = rest.split_at(rest.floor_char_boundary(MAX_TEXT));
            document.rows.push(Row {
                kind: Kind::Line {
                    text: piece.chars().map(visible).collect(),
                    first,
                },
                indent: 0,
                quotes: 0,
                marker: None,
                tight: true,
            });
            document.lines.push(number);
            rest = after;
            first = false;
        }
    }
    document
}

fn visible(c: char) -> char {
    match c {
        '\t' => c,
        // The signs Unicode has for these characters, in their order.
        '\0'..='\u{1f}' => char::from_u32(0x2400 + c as u32).unwrap_or('\u{fffd}'),
        '\u{7f}' => '\u{2421}',
        c if c.is_control() || is_bidi_control(c) => '\u{fffd}',
        c => c,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(document: &Document) -> Vec<(u32, &str)> {
        let rows = document.rows.iter().map(|row| match &row.kind {
            Kind::Line { text, .. } => text.as_str(),
            other => panic!("not a line: {other:?}"),
        });
        document.lines.iter().copied().zip(rows).collect()
    }

    #[test]
    fn every_line_is_a_row() {
        let file = lines("\u{feff}[a]\r\n\n\tb = \"# no heading\"\n");
        assert_eq!(
            texts(&file),
            [(1, "[a]"), (2, ""), (3, "\tb = \"# no heading\"")]
        );
        assert!(!file.truncated);
        assert!(lines("").rows.is_empty());
    }

    #[test]
    fn a_very_long_line_goes_on_under_the_same_number() {
        let long = "é".repeat(MAX_TEXT);
        let file = lines(&format!("{long}\nend"));
        assert_eq!(file.lines, [1, 1, 2]);
        let whole: String = texts(&file)[..2].iter().map(|(_, text)| *text).collect();
        assert_eq!(whole, long);
        let Kind::Line { first, .. } = file.rows[1].kind else {
            panic!("a line")
        };
        assert!(!first);
    }

    #[test]
    fn hidden_characters_show() {
        let file = lines("a\u{1b}[31m\u{202e}b\rc\u{7f}");
        assert_eq!(texts(&file), [(1, "a␛[31m\u{fffd}b␍c␡")]);
    }

    #[test]
    fn a_huge_file_says_it_is_cut() {
        let file = lines(&"x\n".repeat(MAX_ROWS + 1));
        assert_eq!(file.rows.len(), MAX_ROWS);
        assert!(file.truncated);
    }

    #[test]
    fn only_text_is_text() {
        assert_eq!(decode("é".into()).as_deref(), Some("é"));
        assert_eq!(decode(vec![0xff, 0xfe, b'a']), None);
        assert_eq!(decode(b"a\0b".to_vec()), None);
    }

    #[test]
    fn a_line_is_found_by_its_number() {
        let long = "x".repeat(MAX_TEXT + 1);
        let file = lines(&format!("a\n{long}\nc"));
        assert_eq!(file.row_of_line(1), Some(0));
        assert_eq!(file.row_of_line(3), Some(3));
        assert_eq!(file.row_of_line(99), Some(3), "the last one");
        assert_eq!(Document::default().row_of_line(1), None);
    }
}
