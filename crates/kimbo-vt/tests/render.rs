//! The renderer's row read (`Terminal::read_row`): every cell's text,
//! width, style and link, checked against the full snapshot (`dump`) the
//! differential tests already trust, on history and the active area, on
//! compressed history, and on two terminals at once.

use kimbo_vt::{CellText, CellWidth, Config, DumpRow, Hyperlink, RenderCell, RenderRow, Terminal};

#[path = "support/random_output.rs"]
mod random_output;
use random_output::{lines, random_bytes, Rng};

fn term(cols: u16, rows: u16, scrollback_lines: usize) -> Terminal {
    Terminal::new(
        cols,
        rows,
        Config {
            scrollback_lines,
            ..Config::default()
        },
    )
}

/// The first `n` bytes of random program output (styles, links, wide
/// text, clusters, prompts, scroll regions, alternate screen, resets).
fn random_stream(seed: u64, n: usize, rows: u16) -> Vec<u8> {
    let mut rng = Rng(0x2545_f491_4f6c_dd1d ^ seed.wrapping_mul(0x9e37_79b9));
    let mut out = Vec::new();
    let mut step = 0;
    while out.len() < n {
        out.extend(random_bytes(&mut rng, step, rows));
        step += 1;
    }
    out.truncate(n);
    out
}

fn cell_text(cell: &RenderCell) -> String {
    match &cell.text {
        CellText::Empty => String::new(),
        CellText::Char(c) => c.to_string(),
        CellText::Cluster(s) => s.to_string(),
    }
}

/// Asserts that `row` (from `read_row`) shows what `dump` does, cell by
/// cell: text, width, style and the link's target.
fn assert_matches_dump(t: &Terminal, row: &RenderRow, dump: &DumpRow, label: &str) {
    assert_eq!(row.cells.len(), dump.cells.len(), "{label}: cell count");
    assert_eq!(row.wrapped, dump.soft_wrapped, "{label}: wrapped");
    for (x, (cell, want)) in row.cells.iter().zip(&dump.cells).enumerate() {
        let at = format!("{label} col {x}");
        assert_eq!(cell_text(cell), want.text, "{at}: text");
        let width = match cell.width {
            CellWidth::Narrow => 1,
            CellWidth::Wide => 2,
            CellWidth::Spacer => 0,
        };
        assert_eq!(width, want.width, "{at}: width");
        assert_eq!(cell.style, want.style, "{at}: style");
        let link: Option<Hyperlink> = cell.hyperlink.map(|id| {
            t.hyperlink_by_id(id)
                .unwrap_or_else(|| panic!("{at}: link id {id} does not resolve"))
        });
        assert_eq!(
            link.as_ref().map(|l| l.uri.as_str()),
            want.hyperlink.as_deref(),
            "{at}: link uri"
        );
        // The dump names a link's explicit id only on cells with text.
        if !want.text.is_empty() {
            assert_eq!(link.and_then(|l| l.id), want.hyperlink_id, "{at}: link id");
        }
    }
}

/// Reads every row of `t` (history and screen) and checks each against
/// the dump, and that the rows just past both ends read as absent.
/// Returns the history length and the number of linked cells read.
fn assert_all_rows_match_dump(t: &Terminal, label: &str) -> (usize, usize) {
    let dump = t.dump();
    let rows = dump.rows as isize;
    let history = t.history_len();
    assert_eq!(history, dump.scrollback.len(), "{label}: history_len");
    let mut linked_cells = 0;
    let mut row = RenderRow::default();
    for y in -(history as isize)..rows {
        let label = format!("{label} y {y}");
        assert!(t.read_row(y, &mut row), "{label}: read_row");
        let want = if y < 0 {
            &dump.scrollback[(history as isize + y) as usize]
        } else {
            &dump.active[y as usize]
        };
        assert_matches_dump(t, &row, want, &label);
        assert_eq!(
            Some(row.id),
            t.row_id_at((history as isize + y) as usize),
            "{label}: row id"
        );
        linked_cells += row.cells.iter().filter(|c| c.hyperlink.is_some()).count();
    }
    assert!(
        !t.read_row(-(history as isize) - 1, &mut row),
        "{label}: above history"
    );
    assert!(!t.read_row(rows, &mut row), "{label}: below the screen");
    (history, linked_cells)
}

#[test]
fn read_row_matches_dump_on_random_streams() {
    let mut longest_history = 0;
    let mut linked_cells = 0;
    for seed in 1..=8u64 {
        let mut t = term(80, 24, 500);
        t.feed(&random_stream(seed, 4_000, 24));
        let (history, linked) = assert_all_rows_match_dump(&t, &format!("seed {seed}"));
        longest_history = longest_history.max(history);
        linked_cells += linked;
    }
    println!("longest history {longest_history} rows, {linked_cells} linked cells read");
    assert!(longest_history > 0, "no stream left any history");
    assert!(linked_cells > 0, "no stream left a link on screen");
}

/// The random streams above reset and clear often, so they leave little
/// history; this one fills the 500 lines of scrollback (eight pages) and
/// wraps long lines.
#[test]
fn read_row_matches_dump_on_full_history() {
    for seed in 1..=3u64 {
        let mut t = term(80, 24, 500);
        t.feed(&lines(1_000, seed));
        let (history, linked) = assert_all_rows_match_dump(&t, &format!("seed {seed}"));
        assert_eq!(history, 500, "seed {seed}: history full");
        assert!(linked > 100, "seed {seed}: {linked} linked cells");
    }
}

#[test]
fn read_row_reads_compressed_history() {
    let mut t = term(80, 24, 10_000);
    t.feed(&lines(2_000, 0x9e37_79b9_7f4a_7c15));
    let mut before = RenderRow::default();
    assert!(t.read_row(-1500, &mut before));
    assert!(t.compress_cold() > 0, "nothing was compressed");
    let mut after = RenderRow::default();
    assert!(t.read_row(-1500, &mut after));
    assert_eq!(after, before);
    let dump = t.dump();
    let history = dump.scrollback.len();
    assert_matches_dump(&t, &after, &dump.scrollback[history - 1500], "row -1500");
}

#[test]
fn read_row_reuses_capacity() {
    let mut t = term(80, 3, 100);
    let text: String = ('a'..='z').cycle().take(80).collect();
    t.feed(text.as_bytes());
    let mut row = RenderRow::default();
    assert!(t.read_row(0, &mut row));
    let capacity = row.cells.capacity();
    let first = row.cells.as_ptr();
    assert!(t.read_row(0, &mut row));
    assert_eq!(row.cells.capacity(), capacity);
    assert_eq!(row.cells.as_ptr(), first, "the cells were reallocated");
    assert_eq!(row.cells.len(), 80);
    let read: String = row.cells.iter().map(cell_text).collect();
    assert_eq!(read, text);
}

#[test]
fn two_terminals_read_independently() {
    let mut a = term(20, 3, 100);
    let mut b = term(20, 3, 100);
    a.feed(b"\x1b]8;;http://a.example\x07alpha\x1b]8;;\x07");
    b.feed(b"\x1b[1mbravo \x1b]8;id=x;http://b.example\x07link\x1b]8;;\x07");
    let text = |row: &RenderRow| -> String { row.cells.iter().map(cell_text).collect() };
    // One row buffer read from both, in turn.
    let mut row = RenderRow::default();
    assert!(a.read_row(0, &mut row));
    assert_eq!(text(&row).trim_end(), "alpha");
    let a_link = row.cells[0].hyperlink.expect("a's link");
    assert!(b.read_row(0, &mut row));
    assert_eq!(text(&row).trim_end(), "bravo link");
    assert!(row.cells[0]
        .style
        .flags
        .contains(kimbo_vt::StyleFlags::BOLD));
    let b_link = row.cells[6].hyperlink.expect("b's link");
    assert!(a.read_row(0, &mut row));
    assert_eq!(text(&row).trim_end(), "alpha");
    assert!(!row.cells[0]
        .style
        .flags
        .contains(kimbo_vt::StyleFlags::BOLD));
    // Each terminal resolves its own link ids.
    assert_eq!(a.hyperlink_by_id(a_link).unwrap().uri, "http://a.example");
    assert_eq!(
        b.hyperlink_by_id(b_link).unwrap(),
        Hyperlink {
            uri: "http://b.example".into(),
            id: Some("x".into())
        }
    );
}

#[test]
fn wide_and_spacer_cells_are_reported() {
    let mut t = term(10, 2, 0);
    t.feed("a😀b".as_bytes());
    let mut row = RenderRow::default();
    assert!(t.read_row(0, &mut row));
    let widths: Vec<CellWidth> = row.cells[..4].iter().map(|c| c.width).collect();
    assert_eq!(
        widths,
        [
            CellWidth::Narrow,
            CellWidth::Wide,
            CellWidth::Spacer,
            CellWidth::Narrow
        ]
    );
    assert_eq!(row.cells[1].text, CellText::Char('😀'));
    assert_eq!(row.cells[2].text, CellText::Empty);
    assert_eq!(row.cells[3].text, CellText::Char('b'));
}

#[test]
fn grapheme_clusters_read_as_one_cell() {
    let mut t = term(10, 2, 0);
    t.feed("e\u{301}🇨🇭".as_bytes());
    let mut row = RenderRow::default();
    assert!(t.read_row(0, &mut row));
    assert_eq!(row.cells[0].text, CellText::Cluster("e\u{301}".into()));
    assert_eq!(row.cells[1].text, CellText::Cluster("🇨🇭".into()));
    assert_eq!(row.cells[1].width, CellWidth::Wide);
}

/// Link ids name one link for the whole terminal: the same on every row
/// and page it covers, through compression, and different for two links
/// that only share a URI.
#[test]
fn link_ids_are_stable_across_pages() {
    let mut t = term(20, 5, 1_000);
    // One explicit link over 150 rows (three pages), then two links to the
    // same URI without an id, which are two links.
    t.feed(b"\x1b]8;id=doc;http://x.example\x07");
    for _ in 0..150 {
        t.feed(b"docs\r\n");
    }
    t.feed(b"\x1b]8;;\x07\x1b]8;;http://y.example\x07one\x1b]8;;\x07 ");
    t.feed(b"\x1b]8;;http://y.example\x07two\x1b]8;;\x07\r\n");
    let history = t.history_len() as isize;
    let mut row = RenderRow::default();
    let mut ids = Vec::new();
    for y in -history..-history + 150 {
        assert!(t.read_row(y, &mut row));
        ids.push(row.cells[0].hyperlink.expect("a linked cell"));
    }
    assert!(
        ids.iter().all(|&id| id == ids[0]),
        "one link, one id: {ids:?}"
    );
    assert_eq!(
        t.hyperlink_by_id(ids[0]),
        Some(Hyperlink {
            uri: "http://x.example".into(),
            id: Some("doc".into())
        })
    );
    assert!(t.read_row(-history + 150, &mut row));
    let (one, two) = (
        row.cells[0].hyperlink.unwrap(),
        row.cells[4].hyperlink.unwrap(),
    );
    assert_ne!(one, two, "two OSC 8 to one URI are two links");
    assert_eq!(t.hyperlink_by_id(one).unwrap().uri, "http://y.example");
    assert_eq!(t.hyperlink_by_id(two).unwrap().uri, "http://y.example");

    t.compress_cold();
    assert!(t.read_row(-history + 70, &mut row));
    assert_eq!(row.cells[0].hyperlink, Some(ids[0]), "after compression");
}

/// A program that opens a new link for every line (`ls --hyperlink`) does
/// not grow the terminal's link table without bound, even when every row
/// is read as it scrolls by: links scrolled out of history stop counting,
/// while the ones still in the grid keep resolving.
#[test]
fn link_table_does_not_grow_with_links_gone_from_history() {
    let mut t = term(40, 10, 100);
    let mut row = RenderRow::default();
    let mut next = 0;
    // Feeds `n` lines, one new link each, reading every row of history and
    // screen after each 100 lines.
    let mut flood = |t: &mut Terminal, n: usize| {
        for _ in 0..n / 100 {
            let chunk: Vec<u8> = (next..next + 100)
                .flat_map(|i| {
                    format!("\x1b]8;;file:///tmp/f{i}\x07f{i}\x1b]8;;\x07\r\n").into_bytes()
                })
                .collect();
            next += 100;
            t.feed(&chunk);
            for y in -(t.history_len() as isize)..10 {
                assert!(t.read_row(y, &mut row));
            }
        }
    };
    flood(&mut t, 20_000);
    let small = t.memory_bytes();
    flood(&mut t, 200_000);
    let large = t.memory_bytes();
    // Ten times the links read. The table drops dead links once enough
    // new ones came in, so its size saws between the live links and about
    // twice that (or the minimum before a pass); a table that kept every
    // link would be ten times larger.
    assert!(
        large < 2 * small,
        "memory grew from {small} to {large} bytes"
    );
    let history = t.history_len() as isize;
    for y in -history..10 {
        assert!(t.read_row(y, &mut row));
        if let Some(id) = row.cells[0].hyperlink {
            let link = t.hyperlink_by_id(id).expect("a link on screen resolves");
            let text: String = row.cells.iter().map(cell_text).collect();
            assert_eq!(link.uri, format!("file:///tmp/{}", text.trim_end()));
        }
    }
}
