// Ported from Ghostty (MIT), src/terminal/Terminal.zig at vt-1.0.2
// (the fullReset tracked pin test; the rest is kimbo-vt's own).

//! The link-feature API Kimbo's Cmd+click, Cmd+Shift+click, hover image
//! previews, bare file-name resolution and wrapped-path joining read:
//! row identity (`row_id_at`, `row_y`), row text with its column mapping
//! (`row_text`, `line_text`), hyperlinks by row (`hyperlink_at`) and the
//! prompt rows (`prompt_rows`, `prompt_starts`).
//!
//! Everything is checked on what a reader of the grid sees: the text and
//! the columns it maps back to, fed as bytes.

use kimbo_vt::{CellPos, Config, Hyperlink, Terminal};
use kimbo_vt::{PromptKind, RowId};

fn term(cols: u16, rows: u16) -> Terminal {
    Terminal::new(cols, rows, Config::default())
}

fn term_scrollback(cols: u16, rows: u16, scrollback_lines: usize) -> Terminal {
    Terminal::new(
        cols,
        rows,
        Config {
            scrollback_lines,
            ..Config::default()
        },
    )
}

/// The id of active row `y`.
fn active_id(t: &Terminal, y: u16) -> RowId {
    let top = t.dump().scrollback.len();
    t.row_id_at(top + usize::from(y)).expect("an active row")
}

fn text(t: &Terminal, id: RowId) -> String {
    t.row_text(id).expect("a live row").text
}

const PATH: &str = "/Users/someone/Projects/kimbo/screenshot-1.png";

#[test]
fn wrapped_path_is_joinable() {
    assert_eq!(PATH.len(), 46);
    let path = &PATH[..45];
    let mut t = term(20, 5);
    t.feed(path.as_bytes());
    let rows: Vec<_> = (0..3)
        .map(|y| t.row_text(active_id(&t, y)).unwrap())
        .collect();
    assert!(rows[0].soft_wrapped);
    assert!(rows[1].soft_wrapped);
    assert!(!rows[2].soft_wrapped);
    let joined: String = rows.iter().map(|r| r.text.as_str()).collect();
    assert_eq!(joined, path);
    // Each row maps its characters onto its own cells.
    assert_eq!(rows[1].columns, (0..20).collect::<Vec<u16>>());
    assert_eq!(rows[2].columns, (0..5).collect::<Vec<u16>>());
}

#[test]
fn claude_style_indented_continuation_is_not_soft_wrapped() {
    // Claude Code breaks a long path itself and indents the rest: the
    // terminal gets ordinary lines, which the app's joiner handles.
    let mut t = term(30, 5);
    t.feed(b"[image]/Users/someone/Proj\r\n       ects/kimbo/shot.png");
    let first = t.row_text(active_id(&t, 0)).unwrap();
    let second = t.row_text(active_id(&t, 1)).unwrap();
    assert!(!first.soft_wrapped);
    assert!(!second.soft_wrapped);
    assert_eq!(first.text, "[image]/Users/someone/Proj");
    assert_eq!(second.text, "       ects/kimbo/shot.png");
    assert_eq!(second.columns[7], 7, "the indentation keeps its columns");
}

#[test]
fn evicted_row_id_returns_none() {
    let mut t = term_scrollback(10, 3, 5);
    t.feed(b"\x1b]8;;https://example.com\x07link\x1b]8;;\x07");
    let id = active_id(&t, 0);
    assert_eq!(text(&t, id), "link");
    assert!(t.hyperlink_at(id, 0).is_some());
    for i in 0..20 {
        t.feed(format!("\r\nline {i}").as_bytes());
    }
    assert_eq!(t.row_text(id), None);
    assert_eq!(t.hyperlink_at(id, 0), None);
    assert_eq!(t.row_y(id), None);
    assert_eq!(t.line_text(id, usize::MAX), None);
}

#[test]
fn row_id_survives_scrolling() {
    let mut t = term(10, 3);
    t.feed(b"one\r\ntwo\r\nthree");
    let id = active_id(&t, 1);
    assert_eq!(t.row_y(id), Some(1));
    t.feed(b"\r\nfour\r\nfive\r\nsix");
    assert_eq!(text(&t, id), "two");
    // Three rows scrolled into history: the row is now row 1 of the
    // scrollback, counted from the oldest.
    assert_eq!(t.row_y(id), Some(1));
    assert_eq!(t.row_id_at(1), Some(id));
}

#[test]
fn hyperlink_lookup_by_row_id() {
    let mut t = term(20, 3);
    t.feed(b"a\r\nb\r\n  \x1b]8;id=shot;file:///tmp/shot.png\x07shot\x1b]8;;\x07");
    let id = active_id(&t, 2);
    t.feed(b"\r\nscrolled");
    assert_eq!(active_id(&t, 1), id, "the link row moved up one");
    let expected = Hyperlink {
        uri: "file:///tmp/shot.png".into(),
        id: Some("shot".into()),
    };
    for col in 2..6 {
        assert_eq!(t.hyperlink_at(id, col), Some(expected.clone()), "col {col}");
    }
    assert_eq!(t.hyperlink_at(id, 1), None);
    assert_eq!(t.hyperlink_at(id, 6), None);
    assert_eq!(t.hyperlink_at(id, 500), None, "past the edge");
}

#[test]
fn two_terminals_row_ids_are_independent() {
    let mut a = term_scrollback(10, 3, 2);
    let mut b = term_scrollback(10, 3, 2);
    b.feed(b"bee\r\nbuzz");
    let b_ids: Vec<RowId> = (0..3).map(|y| active_id(&b, y)).collect();
    let b_text: Vec<_> = b_ids.iter().map(|&id| b.row_text(id)).collect();

    // The same ids exist in `a` (each terminal counts its own): scroll,
    // evict, reflow and reset there.
    a.feed(b"ant\r\nant\r\nant\r\nant\r\nant\r\nant\r\n");
    a.resize(4, 3);
    a.feed(b"\x1bc");
    assert_eq!(a.row_text(b_ids[0]), None, "evicted or reset in a");

    // `b` is untouched.
    let after: Vec<_> = b_ids.iter().map(|&id| b.row_text(id)).collect();
    assert_eq!(after, b_text);
    assert_eq!(text(&b, b_ids[0]), "bee");
    assert_eq!(text(&b, b_ids[1]), "buzz");
    assert_eq!((0..3).map(|y| active_id(&b, y)).collect::<Vec<_>>(), b_ids);
}

#[test]
fn row_text_maps_wide_chars_graphemes_and_spacers() {
    let mut t = term(10, 2);
    // A wide character, then a cluster of two code points in one cell.
    t.feed("a中be\u{301}x".as_bytes());
    let row = t.row_text(active_id(&t, 0)).unwrap();
    assert_eq!(row.text, "a中be\u{301}x");
    // The spacer tail of 中 is skipped; both code points of the cluster
    // start at its cell.
    assert_eq!(row.columns, vec![0, 1, 3, 4, 4, 5]);
    assert_eq!(row.columns.len(), row.text.chars().count());
    // Byte offsets (what a regex returns) map to the same columns.
    assert_eq!(row.column_at_byte(0), Some(0));
    assert_eq!(row.column_at_byte(1), Some(1), "中");
    assert_eq!(row.column_at_byte(4), Some(3), "b");
    assert_eq!(row.column_at_byte(row.text.len() - 1), Some(5), "x");
    assert_eq!(row.column_at_byte(2), None, "inside 中");
    assert_eq!(row.column_at_byte(row.text.len()), None, "past the end");
}

#[test]
fn row_text_keeps_leading_and_inner_blanks_and_trims_trailing() {
    let mut t = term(20, 2);
    // Empty cells (moved over with CUF) and spaces in the middle become
    // spaces; trailing spaces and empty cells are dropped.
    t.feed(b"  ab\x1b[2Ccd   ");
    let row = t.row_text(active_id(&t, 0)).unwrap();
    assert_eq!(row.text, "  ab  cd");
    assert_eq!(row.columns, (0..8).collect::<Vec<u16>>());
    assert!(!row.soft_wrapped);

    let empty = t.row_text(active_id(&t, 1)).unwrap();
    assert_eq!(empty.text, "");
    assert!(empty.columns.is_empty());
}

#[test]
fn soft_wrapped_row_keeps_its_blanks_up_to_the_edge() {
    // The wrap falls right after a space: the first row must keep it, or
    // joining the rows would lose it.
    let mut t = term(10, 3);
    t.feed(b"aaaaaaaaa bbb");
    let first = t.row_text(active_id(&t, 0)).unwrap();
    assert!(first.soft_wrapped);
    assert_eq!(first.text, "aaaaaaaaa ");
    let second = t.row_text(active_id(&t, 1)).unwrap();
    assert_eq!(format!("{}{}", first.text, second.text), "aaaaaaaaa bbb");
}

#[test]
fn wide_char_that_wraps_leaves_a_skipped_spacer_head() {
    let mut t = term(5, 3);
    t.feed("abcd中x".as_bytes());
    let first = t.row_text(active_id(&t, 0)).unwrap();
    assert!(first.soft_wrapped);
    assert_eq!(first.text, "abcd", "the spacer head at column 4 is skipped");
    assert_eq!(first.columns, vec![0, 1, 2, 3]);
    let second = t.row_text(active_id(&t, 1)).unwrap();
    assert_eq!(second.text, "中x");
    assert_eq!(second.columns, vec![0, 2]);
}

#[test]
fn line_text_joins_a_soft_wrapped_run_with_cell_positions() {
    let mut t = term(20, 5);
    t.feed(b"$ ls\r\n");
    t.feed(PATH.as_bytes());
    t.feed(b"\r\nnext");
    let rows: Vec<RowId> = (1..4).map(|y| active_id(&t, y)).collect();
    // From any row of the run, the whole run.
    for &from in &rows {
        let line = t.line_text(from, usize::MAX).unwrap();
        assert_eq!(line.text, PATH);
        assert_eq!(line.rows, rows);
        assert!(line.starts_line && line.ends_line);
        assert_eq!(line.cells.len(), PATH.chars().count());
        assert_eq!(
            line.cells[0],
            CellPos {
                row: rows[0],
                col: 0
            }
        );
        assert_eq!(
            line.cells[19],
            CellPos {
                row: rows[0],
                col: 19
            }
        );
        assert_eq!(
            line.cells[20],
            CellPos {
                row: rows[1],
                col: 0
            }
        );
        assert_eq!(
            line.cells[45],
            CellPos {
                row: rows[2],
                col: 5
            }
        );
    }
    // Hard newlines end the run.
    let prompt = t.line_text(active_id(&t, 0), usize::MAX).unwrap();
    assert_eq!(prompt.text, "$ ls");
    assert_eq!(prompt.rows, vec![active_id(&t, 0)]);
    let next = t.line_text(active_id(&t, 4), usize::MAX).unwrap();
    assert_eq!(next.text, "next");
}

#[test]
fn line_text_stops_at_the_row_limit() {
    let mut t = term(10, 6);
    t.feed(&[b'x'; 45]);
    let ids: Vec<RowId> = (0..5).map(|y| active_id(&t, y)).collect();
    let line = t.line_text(ids[2], 1).unwrap();
    assert_eq!(line.rows, ids[1..4]);
    assert_eq!(line.text, "x".repeat(30));
    assert!(!line.starts_line, "cut above");
    assert!(!line.ends_line, "cut below");
    assert_eq!(
        line.cells[0],
        CellPos {
            row: ids[1],
            col: 0
        }
    );
    let alone = t.line_text(ids[4], 0).unwrap();
    assert_eq!(alone.rows, vec![ids[4]]);
    assert!(!alone.starts_line && alone.ends_line);
}

#[test]
fn line_text_whose_start_was_evicted_does_not_start_the_line() {
    let mut t = term_scrollback(10, 2, 1);
    // Five rows of one line: the first two are evicted.
    t.feed(&[b'y'; 50]);
    let oldest = t.row_id_at(0).unwrap();
    let line = t.line_text(oldest, usize::MAX).unwrap();
    assert_eq!(line.text, "y".repeat(30));
    assert!(!line.starts_line, "its first rows are gone");
    assert!(line.ends_line);
}

#[test]
fn hyperlink_at_gives_the_uri_and_only_an_explicit_id() {
    let mut t = term(20, 2);
    t.feed(b"\x1b]8;id=a1;https://x.test/1\x07AB\x1b]8;;\x07 ");
    t.feed(b"\x1b]8;;https://x.test/2\x07CD\x1b]8;;\x07");
    let id = active_id(&t, 0);
    assert_eq!(
        t.hyperlink_at(id, 1),
        Some(Hyperlink {
            uri: "https://x.test/1".into(),
            id: Some("a1".into()),
        })
    );
    assert_eq!(t.hyperlink_at(id, 2), None);
    // A link without `id=` has an implicit id, which is internal.
    assert_eq!(
        t.hyperlink_at(id, 3),
        Some(Hyperlink {
            uri: "https://x.test/2".into(),
            id: None,
        })
    );
}

#[test]
fn row_id_at_covers_scrollback_then_active() {
    let mut t = term(10, 2);
    t.feed(b"0\r\n1\r\n2\r\n3");
    // Two rows of history, two active.
    for (y, expected) in ["0", "1", "2", "3"].iter().enumerate() {
        let id = t.row_id_at(y).unwrap();
        assert_eq!(text(&t, id), *expected);
        assert_eq!(t.row_y(id), Some(y));
    }
    assert_eq!(t.row_id_at(4), None);
    assert_eq!(t.row_text(RowId(u64::MAX)), None, "never issued");
}

#[test]
fn rows_moved_by_insert_and_delete_line_keep_their_ids() {
    let mut t = term(10, 5);
    t.feed(b"a\r\nb\r\nc\r\nd\r\ne");
    let ids: Vec<RowId> = (0..5).map(|y| active_id(&t, y)).collect();
    // IL at row 2 (1-based): rows b, c, d move down, e falls off.
    t.feed(b"\x1b[2;1H\x1b[L");
    assert_eq!(t.row_y(ids[0]), Some(0));
    assert_eq!(t.row_y(ids[1]), Some(2));
    assert_eq!(text(&t, ids[1]), "b");
    assert_eq!(t.row_y(ids[3]), Some(4));
    assert_eq!(t.row_text(ids[4]), None, "pushed off the bottom");
    let inserted = active_id(&t, 1);
    assert!(!ids.contains(&inserted), "a new row has a new id");
    // DL at row 1: everything below moves up.
    t.feed(b"\x1b[1;1H\x1b[M");
    assert_eq!(t.row_text(ids[0]), None, "deleted");
    assert_eq!(t.row_y(ids[1]), Some(1));
    assert_eq!(text(&t, ids[2]), "c");
}

#[test]
fn row_ids_resolve_after_a_narrowing_reflow_and_eviction() {
    let mut t = term_scrollback(20, 4, 100);
    // Short lines that do not split and long ones that do.
    for i in 0..30 {
        if i % 3 == 0 {
            t.feed(format!("long {i:02} {}\r\n", "z".repeat(8)).as_bytes());
        } else {
            t.feed(format!("short {i:02}\r\n").as_bytes());
        }
    }
    let total = t.dump().scrollback.len() + 4;
    let before: Vec<(RowId, String)> = (0..total)
        .map(|y| {
            let id = t.row_id_at(y).unwrap();
            (id, text(&t, id))
        })
        .collect();
    t.resize(10, 4);
    // Unsplit rows keep their ids and text; split rows keep their first
    // row's id, which now holds the start of the line.
    for (id, old) in &before {
        if old.is_empty() {
            continue;
        }
        if old.len() <= 10 {
            assert_eq!(&text(&t, *id), old);
        } else {
            assert_eq!(text(&t, *id), old[..10]);
        }
    }
    // Every row of the reflowed list resolves to where it is.
    let total = t.dump().scrollback.len() + 4;
    for y in 0..total {
        let id = t.row_id_at(y).unwrap();
        assert_eq!(t.row_y(id), Some(y), "row {y}");
    }
    // Then output evicts the oldest rows, and only those stop resolving.
    for i in 0..120 {
        t.feed(format!("more {i}\r\n").as_bytes());
    }
    let first = t.row_id_at(0).unwrap();
    for (id, _) in &before {
        if let Some(y) = t.row_y(*id) {
            assert_eq!(t.row_id_at(y), Some(*id));
        }
    }
    assert_eq!(t.row_y(before[0].0), None, "evicted");
    assert_eq!(t.row_y(first), Some(0));
}

#[test]
fn reset_never_reuses_row_ids() {
    let mut t = term(10, 3);
    t.feed(b"before\r\n\r\n\r\n");
    let old: Vec<RowId> = (0..t.dump().scrollback.len() + 3)
        .map(|y| t.row_id_at(y).unwrap())
        .collect();
    t.feed(b"\x1bcafter");
    for &id in &old {
        assert_eq!(t.row_text(id), None, "{id:?} resolved after RIS");
    }
    let new = active_id(&t, 0);
    assert!(!old.contains(&new));
    assert_eq!(text(&t, new), "after");
}

// Ghostty: Terminal.zig "Terminal: fullReset tracked pins".
#[test]
fn full_reset_tracked_pins() {
    // Dropped: Ghostty asserts the pin is still valid after the reset. A
    // RowId from before RIS resolves to nothing instead, never to a row of
    // the new screen; that is what is asserted.
    let mut t = term(80, 80);
    let pin = active_id(&t, t.cursor().y);
    t.feed(b"\x1bc");
    assert_eq!(t.row_text(pin), None);
    assert_eq!(t.row_y(pin), None);
    assert_eq!(t.hyperlink_at(pin, 0), None);
    assert_ne!(active_id(&t, t.cursor().y), pin);
}

#[test]
fn alternate_screen_rows_have_their_own_ids() {
    let mut t = term(10, 3);
    t.feed(b"shell");
    let primary = active_id(&t, 0);
    t.feed(b"\x1b[?1049h\x1b[Hvim");
    let alt = active_id(&t, 0);
    assert_ne!(alt, primary);
    assert_eq!(text(&t, alt), "vim");
    // An id names the screen that made it, whichever is active.
    assert_eq!(text(&t, primary), "shell");
    t.feed(b"\x1b[?1049l");
    assert_eq!(active_id(&t, 0), primary);
    assert_eq!(text(&t, alt), "vim", "the alternate screen keeps its rows");
    assert_eq!(t.row_y(alt), None, "positions are on the active screen");

    // A reset drops the alternate screen; a new one never reuses its ids.
    t.feed(b"\x1bc\x1b[?1049h");
    assert_eq!(t.row_text(alt), None);
    let alt_ids: Vec<RowId> = (0..3).map(|y| active_id(&t, y)).collect();
    assert!(!alt_ids.contains(&alt));
}

#[test]
fn prompt_rows_and_starts_follow_the_marks() {
    let mut t = term(10, 4);
    // A prompt that wraps onto a continuation row, output, then a second
    // prompt.
    t.feed(b"\x1b]133;A\x07$ long-prompt\x1b]133;B\x07\x1b]133;C\x07\r\nout\r\n");
    t.feed(b"\x1b]133;D;0\x07\x1b]133;A\x07$ \x1b]133;B\x07\x1b]133;C\x07");
    let marks: Vec<(RowId, PromptKind)> = t.prompt_rows().collect();
    let all: Vec<RowId> = (0..t.dump().scrollback.len() + 4)
        .map(|y| t.row_id_at(y).unwrap())
        .collect();
    assert_eq!(
        marks,
        vec![
            (all[0], PromptKind::Prompt),
            (all[1], PromptKind::PromptContinuation),
            (all[3], PromptKind::Prompt),
        ]
    );
    // The starts skip the continuation.
    let starts: Vec<RowId> = t.prompt_starts().collect();
    assert_eq!(starts, vec![all[0], all[3]]);
    assert_eq!(text(&t, starts[1]), "$");

    // Output scrolls the first prompt into history; it is still found.
    t.feed(b"\r\n\r\n\r\n\r\n");
    assert_eq!(t.prompt_starts().collect::<Vec<_>>(), starts);
    assert!(t.row_y(starts[0]).unwrap() < t.dump().scrollback.len());
}

#[test]
fn row_lookups_stay_correct_over_10k_rows_after_a_narrowing_reflow() {
    let mut t = term_scrollback(80, 24, 10_000);
    for i in 0..12_000 {
        // Every fourth line is long enough to split at 50 columns.
        if i % 4 == 0 {
            t.feed(format!("{i:05} {}\r\n", "w".repeat(60)).as_bytes());
        } else {
            t.feed(format!("{i:05}\r\n").as_bytes());
        }
    }
    t.resize(50, 24);
    let total = t.dump().scrollback.len() + 24;
    assert_eq!(total, 10_024);
    let ids: Vec<RowId> = (0..total).map(|y| t.row_id_at(y).unwrap()).collect();
    // That no lookup scans is checked by counting rows read, in
    // storage::row_index's tests.
    for (y, &id) in ids.iter().enumerate() {
        assert_eq!(t.row_y(id), Some(y));
    }
}

/// Memory after 12k lines at 80x24 with 10k lines of scrollback, with or
/// without a status line held below a scroll region (apt-style progress
/// output, `scroll_above`).
fn memory_after_output(status_line: bool) -> usize {
    let mut t = term_scrollback(80, 24, 10_000);
    if status_line {
        t.feed(b"\x1b[1;23r\x1b[24;1Hstatus\x1b[22;1H");
    }
    for i in 0..12_000 {
        t.feed(format!("line {i:05} some output text here\r\n").as_bytes());
    }
    assert_eq!(t.dump().scrollback.len(), 10_000);
    t.memory_bytes()
}

#[test]
fn memory_with_a_status_line_region_stays_in_budget() {
    let cells = 10_024.0 * 80.0;
    let plain = memory_after_output(false);
    let region = memory_after_output(true);
    let per_cell = region as f64 / cells;
    // Budget: 8 bytes per cell plus 15 %.
    assert!(per_cell <= 9.2, "{per_cell:.3} bytes per cell");
    assert!(
        region <= plain + plain / 50,
        "region {region} bytes vs plain {plain}"
    );
}

#[test]
fn hyperlink_on_a_scrollback_row_resolves_until_evicted() {
    let mut t = term_scrollback(20, 3, 4);
    t.feed(b"\x1b]8;id=doc;file:///tmp/notes.md\x07notes\x1b]8;;\x07");
    let id = active_id(&t, 0);
    t.feed(b"\r\n1\r\n2\r\n3");
    assert!(
        t.row_y(id).unwrap() < t.dump().scrollback.len(),
        "in history"
    );
    let expected = Hyperlink {
        uri: "file:///tmp/notes.md".into(),
        id: Some("doc".into()),
    };
    assert_eq!(t.hyperlink_at(id, 0), Some(expected.clone()));
    assert_eq!(t.hyperlink_at(id, 4), Some(expected));
    assert_eq!(t.hyperlink_at(id, 5), None);
    // Four rows of history at most: four more lines evict it.
    t.feed(b"\r\n4\r\n5\r\n6\r\n7");
    assert_eq!(t.row_y(id), None);
    assert_eq!(t.hyperlink_at(id, 0), None);
}

/// `cell_at_byte` finds the cell of a character by its byte offset, past
/// a wide character, and nothing for a byte inside one.
#[test]
fn cell_at_byte_maps_byte_offsets_to_cells() {
    let mut t = term(8, 3);
    t.feed("a日b".as_bytes());
    let id = active_id(&t, 0);
    let line = t.line_text(id, usize::MAX).unwrap();
    let at = |col| Some(CellPos { row: id, col });
    assert_eq!(line.cell_at_byte(0), at(0));
    assert_eq!(line.cell_at_byte(1), at(1));
    assert_eq!(line.cell_at_byte(4), at(3));
    assert_eq!(line.cell_at_byte(2), None, "inside 日");
    assert_eq!(line.cell_at_byte(99), None);
}
