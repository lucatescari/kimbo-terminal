//! [`GridDump`]: a plain-value snapshot of a terminal, for tests and for the
//! reference tool that compares kimbo-vt with Ghostty.
//!
//! The format is engine-neutral: no row ids, style ids or other internal
//! handles, only what a user could see. Conventions both engines follow:
//!
//! * Every row has exactly `cols` cells.
//! * `text` is the cell's whole grapheme cluster, `""` for an empty cell.
//! * `width` is 1 for a narrow or empty cell, 2 for the first column of a
//!   wide character, 0 for the column a wide character covers (spacer tail)
//!   and for a spacer head (the last column of a row whose wide character
//!   wrapped to the next row).
//! * `style` is the cell's full style. A blank cell that only carries a
//!   background (from an erase or a scroll with a coloured pen) has a style
//!   with only `bg` set.
//! * `hyperlink` is the OSC 8 URI and `hyperlink_id` the `id=` the program
//!   gave it; a link without one has `None` (its implicit id is internal
//!   and differs between engines only in numbering), and so has a cell
//!   without text (Ghostty's formatter, the only way to read an id there,
//!   writes no link for it; its URI is still compared). `cursor_hyperlink`
//!   and `cursor_hyperlink_id` are the link the cursor writes new text with.
//! * `prompt` is the row's OSC 133 mark and `semantic` the cell's OSC 133
//!   content kind (Ghostty's `Row.semantic_prompt` and
//!   `Cell.semantic_content`).
//! * Colours stay unresolved in cells: a cell's `fg`, `bg` and
//!   `underline_color` are `Default`, a palette index or a direct colour, as
//!   the program set them. `palette` holds the 256 colours now in effect
//!   (the default palette with the program's OSC 4 changes), so two dumps
//!   agree on what a palette index means. `foreground`, `background` and
//!   `cursor_color` are the dynamic colours in effect (the OSC 10 to 12
//!   override, else the app's default), `None` when neither is set.
//! * `scrollback` runs oldest first; its last row is the one just above the
//!   active area.

use serde::{Deserialize, Serialize};

use crate::storage::cell::{SemanticContent, Style};
use crate::storage::row::PromptKind;
use crate::terminal::{CursorState, Rgb};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GridDump {
    pub cols: u16,
    pub rows: u16,
    pub active: Vec<DumpRow>,
    pub scrollback: Vec<DumpRow>,
    pub cursor: CursorState,
    pub alt_screen: bool,
    pub title: String,
    pub cwd: Option<String>,
    pub palette: Vec<Rgb>,
    pub foreground: Option<Rgb>,
    pub background: Option<Rgb>,
    pub cursor_color: Option<Rgb>,
    /// The URI of the OSC 8 link the cursor writes with.
    pub cursor_hyperlink: Option<String>,
    /// That link's explicit id.
    pub cursor_hyperlink_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DumpRow {
    pub cells: Vec<DumpCell>,
    /// The row continues on the next one (autowrap, not a newline).
    pub soft_wrapped: bool,
    /// The row continues a soft wrap from the row above (Ghostty's
    /// `wrap_continuation`). Usually the row above's `soft_wrapped`, but
    /// rows moved by scrolls and line edits keep their own.
    pub wrap_continuation: bool,
    /// The row's OSC 133 prompt mark.
    pub prompt: PromptKind,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DumpCell {
    pub text: String,
    pub width: u8,
    pub style: Style,
    pub hyperlink: Option<String>,
    /// The link's explicit OSC 8 id; `None` for an implicit one and for a
    /// cell without text.
    pub hyperlink_id: Option<String>,
    /// What the shell marked the cell as (OSC 133).
    pub semantic: SemanticContent,
}

impl DumpCell {
    /// An empty, unstyled, narrow cell.
    pub fn blank() -> Self {
        DumpCell {
            text: String::new(),
            width: 1,
            style: Style::default(),
            hyperlink: None,
            hyperlink_id: None,
            semantic: SemanticContent::Output,
        }
    }
}

impl DumpRow {
    /// The row's text: empty cells read as spaces, columns covered by a wide
    /// character are skipped and trailing spaces are trimmed.
    pub fn text(&self) -> String {
        let mut s = String::new();
        for cell in &self.cells {
            if cell.width == 0 {
                continue;
            }
            if cell.text.is_empty() {
                s.push(' ');
            } else {
                s.push_str(&cell.text);
            }
        }
        s.truncate(s.trim_end_matches(' ').len());
        s
    }
}

impl GridDump {
    /// The active area as text, rows joined with `\n` and trailing empty
    /// rows dropped: the same string as Ghostty's `plainString` in its tests.
    pub fn plain_text(&self) -> String {
        let mut lines: Vec<String> = self.active.iter().map(DumpRow::text).collect();
        while lines.last().is_some_and(String::is_empty) {
            lines.pop();
        }
        lines.join("\n")
    }

    /// Every difference between `self` (kimbo-vt) and `other` (Ghostty), one
    /// line each, in the form `row R col C: field kimbo=.. ghostty=..`.
    ///
    /// Active rows are numbered from the top of the screen. Scrollback rows
    /// are compared newest first, `scrollback row -1` being the row right
    /// above the active area, so a difference in history length does not
    /// shift every comparison. A row with differences is introduced by a
    /// line with both rows' text.
    pub fn diff(&self, other: &GridDump) -> Vec<String> {
        let mut out = Vec::new();
        let mut field = |name: &str, kimbo: String, ghostty: String| {
            if kimbo != ghostty {
                out.push(format!("{name}: kimbo={kimbo} ghostty={ghostty}"));
            }
        };
        field("cols", self.cols.to_string(), other.cols.to_string());
        field("rows", self.rows.to_string(), other.rows.to_string());
        field(
            "cursor",
            format!("{:?}", self.cursor),
            format!("{:?}", other.cursor),
        );
        field(
            "alt_screen",
            self.alt_screen.to_string(),
            other.alt_screen.to_string(),
        );
        field(
            "title",
            format!("{:?}", self.title),
            format!("{:?}", other.title),
        );
        field("cwd", format!("{:?}", self.cwd), format!("{:?}", other.cwd));
        field(
            "foreground",
            format!("{:?}", self.foreground),
            format!("{:?}", other.foreground),
        );
        field(
            "background",
            format!("{:?}", self.background),
            format!("{:?}", other.background),
        );
        field(
            "cursor_color",
            format!("{:?}", self.cursor_color),
            format!("{:?}", other.cursor_color),
        );
        field(
            "cursor_hyperlink",
            format!("{:?}", self.cursor_hyperlink),
            format!("{:?}", other.cursor_hyperlink),
        );
        field(
            "cursor_hyperlink_id",
            format!("{:?}", self.cursor_hyperlink_id),
            format!("{:?}", other.cursor_hyperlink_id),
        );
        field(
            "palette entries",
            self.palette.len().to_string(),
            other.palette.len().to_string(),
        );
        for (i, (a, b)) in self.palette.iter().zip(&other.palette).enumerate() {
            field(&format!("palette {i}"), format!("{a:?}"), format!("{b:?}"));
        }
        field(
            "active rows",
            self.active.len().to_string(),
            other.active.len().to_string(),
        );
        field(
            "scrollback rows",
            self.scrollback.len().to_string(),
            other.scrollback.len().to_string(),
        );

        for (y, (a, b)) in self.active.iter().zip(&other.active).enumerate() {
            diff_row(&format!("row {y}"), a, b, &mut out);
        }
        for (i, (a, b)) in self
            .scrollback
            .iter()
            .rev()
            .zip(other.scrollback.iter().rev())
            .enumerate()
        {
            diff_row(&format!("scrollback row -{}", i + 1), a, b, &mut out);
        }
        out
    }
}

fn diff_row(label: &str, a: &DumpRow, b: &DumpRow, out: &mut Vec<String>) {
    if a == b {
        return;
    }
    out.push(format!(
        "{label}: text kimbo={:?} ghostty={:?}",
        a.text(),
        b.text()
    ));
    if a.soft_wrapped != b.soft_wrapped {
        out.push(format!(
            "{label}: soft_wrapped kimbo={} ghostty={}",
            a.soft_wrapped, b.soft_wrapped
        ));
    }
    if a.wrap_continuation != b.wrap_continuation {
        out.push(format!(
            "{label}: wrap_continuation kimbo={} ghostty={}",
            a.wrap_continuation, b.wrap_continuation
        ));
    }
    if a.prompt != b.prompt {
        out.push(format!(
            "{label}: prompt kimbo={:?} ghostty={:?}",
            a.prompt, b.prompt
        ));
    }
    if a.cells.len() != b.cells.len() {
        out.push(format!(
            "{label}: cells kimbo={} ghostty={}",
            a.cells.len(),
            b.cells.len()
        ));
    }
    for (x, (ca, cb)) in a.cells.iter().zip(&b.cells).enumerate() {
        let mut field = |name: &str, kimbo: String, ghostty: String| {
            if kimbo != ghostty {
                out.push(format!(
                    "{label} col {x}: {name} kimbo={kimbo} ghostty={ghostty}"
                ));
            }
        };
        field("text", format!("{:?}", ca.text), format!("{:?}", cb.text));
        field("width", ca.width.to_string(), cb.width.to_string());
        let (sa, sb) = (&ca.style, &cb.style);
        field("fg", format!("{:?}", sa.fg), format!("{:?}", sb.fg));
        field("bg", format!("{:?}", sa.bg), format!("{:?}", sb.bg));
        field(
            "underline_color",
            format!("{:?}", sa.underline_color),
            format!("{:?}", sb.underline_color),
        );
        field(
            "underline",
            format!("{:?}", sa.underline),
            format!("{:?}", sb.underline),
        );
        field(
            "flags",
            format!("{:?}", sa.flags),
            format!("{:?}", sb.flags),
        );
        field(
            "hyperlink",
            format!("{:?}", ca.hyperlink),
            format!("{:?}", cb.hyperlink),
        );
        field(
            "hyperlink_id",
            format!("{:?}", ca.hyperlink_id),
            format!("{:?}", cb.hyperlink_id),
        );
        field(
            "semantic",
            format!("{:?}", ca.semantic),
            format!("{:?}", cb.semantic),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::cell::{Color, StyleFlags};
    use crate::terminal::CursorStyle;

    fn row(text: &str, cols: usize) -> DumpRow {
        let mut cells: Vec<DumpCell> = text
            .chars()
            .map(|c| DumpCell {
                text: c.to_string(),
                ..DumpCell::blank()
            })
            .collect();
        cells.resize(cols, DumpCell::blank());
        DumpRow {
            cells,
            soft_wrapped: false,
            wrap_continuation: false,
            prompt: PromptKind::None,
        }
    }

    fn dump(active: &[&str], scrollback: &[&str]) -> GridDump {
        GridDump {
            cols: 4,
            rows: active.len() as u16,
            active: active.iter().map(|t| row(t, 4)).collect(),
            scrollback: scrollback.iter().map(|t| row(t, 4)).collect(),
            cursor: CursorState {
                x: 0,
                y: 0,
                visible: true,
                style: CursorStyle::Block,
                blinking: false,
            },
            alt_screen: false,
            title: String::new(),
            cwd: None,
            palette: vec![Rgb::default(); 256],
            foreground: None,
            background: None,
            cursor_color: None,
            cursor_hyperlink: None,
            cursor_hyperlink_id: None,
        }
    }

    #[test]
    fn dump_carries_explicit_link_ids_and_the_cursor_link() {
        use crate::{Config, Terminal};
        let mut t = Terminal::new(10, 2, Config::default());
        t.feed(b"\x1b]8;id=a;http://x\x07a\x1b]8;;http://y\x07b");
        let d = t.dump();
        assert_eq!(d.active[0].cells[0].hyperlink_id.as_deref(), Some("a"));
        assert_eq!(d.active[0].cells[1].hyperlink.as_deref(), Some("http://y"));
        assert_eq!(d.active[0].cells[1].hyperlink_id, None);
        assert_eq!(d.active[0].cells[2].hyperlink_id, None);
        assert_eq!(d.cursor_hyperlink.as_deref(), Some("http://y"));
        assert_eq!(d.cursor_hyperlink_id, None);
        t.feed(b"\x1b]8;id=c;http://z\x07");
        let d = t.dump();
        assert_eq!(d.cursor_hyperlink.as_deref(), Some("http://z"));
        assert_eq!(d.cursor_hyperlink_id.as_deref(), Some("c"));
        let mut other = d.clone();
        other.active[0].cells[0].hyperlink_id = Some("b".into());
        other.cursor_hyperlink_id = None;
        assert_eq!(
            d.diff(&other),
            vec![
                "cursor_hyperlink_id: kimbo=Some(\"c\") ghostty=None".to_string(),
                "row 0: text kimbo=\"ab\" ghostty=\"ab\"".to_string(),
                "row 0 col 0: hyperlink_id kimbo=Some(\"a\") ghostty=Some(\"b\")".to_string(),
            ]
        );
    }

    #[test]
    fn equal_dumps_have_no_diff() {
        let a = dump(&["ab", ""], &["x"]);
        assert!(a.diff(&a.clone()).is_empty());
    }

    #[test]
    fn diff_names_row_column_and_field() {
        let a = dump(&["ab", ""], &[]);
        let mut b = a.clone();
        b.active[0].cells[1].text = "c".into();
        b.active[1].cells[2].style.fg = Color::Rgb(1, 2, 3);
        b.active[1].cells[2].style.flags = StyleFlags::BOLD;
        b.active[1].soft_wrapped = true;
        b.title = "t".into();
        assert_eq!(
            a.diff(&b),
            [
                r#"title: kimbo="" ghostty="t""#,
                r#"row 0: text kimbo="ab" ghostty="ac""#,
                r#"row 0 col 1: text kimbo="b" ghostty="c""#,
                r#"row 1: text kimbo="" ghostty="""#,
                "row 1: soft_wrapped kimbo=false ghostty=true",
                "row 1 col 2: fg kimbo=Default ghostty=Rgb(1, 2, 3)",
                "row 1 col 2: flags kimbo=StyleFlags(0x0) ghostty=StyleFlags(BOLD)",
            ]
        );
    }

    #[test]
    fn diff_names_the_palette_and_the_dynamic_colours() {
        let a = dump(&["ab"], &[]);
        let mut b = a.clone();
        b.palette[1] = Rgb::new(1, 2, 3);
        b.palette[255] = Rgb::new(4, 5, 6);
        b.foreground = Some(Rgb::new(7, 8, 9));
        b.cursor_color = Some(Rgb::new(0, 0, 1));
        assert_eq!(
            a.diff(&b),
            [
                "foreground: kimbo=None ghostty=Some(Rgb { r: 7, g: 8, b: 9 })",
                "cursor_color: kimbo=None ghostty=Some(Rgb { r: 0, g: 0, b: 1 })",
                "palette 1: kimbo=Rgb { r: 0, g: 0, b: 0 } ghostty=Rgb { r: 1, g: 2, b: 3 }",
                "palette 255: kimbo=Rgb { r: 0, g: 0, b: 0 } ghostty=Rgb { r: 4, g: 5, b: 6 }",
            ]
        );
        // The palette is not part of a cell: a cell that points at palette
        // entry 1 is the same cell whatever the entry holds.
        let mut c = a.clone();
        c.active[0].cells[0].style.fg = Color::Palette(1);
        let mut d = c.clone();
        d.palette[1] = Rgb::new(9, 9, 9);
        assert_eq!(c.active, d.active);
    }

    #[test]
    fn scrollback_is_compared_newest_first() {
        // Ghostty kept one more (older) row; the rows both kept still match.
        let a = dump(&[""], &["b", "c"]);
        let b = dump(&[""], &["a", "b", "c"]);
        assert_eq!(a.diff(&b), ["scrollback rows: kimbo=2 ghostty=3"]);
        let mut c = b.clone();
        c.scrollback[2].cells[0].text = "z".into();
        assert!(a
            .diff(&c)
            .contains(&r#"scrollback row -1 col 0: text kimbo="c" ghostty="z""#.to_string()));
    }

    #[test]
    fn row_text_and_plain_text() {
        let mut r = row("a b", 6);
        assert_eq!(r.text(), "a b");
        r.cells[3].width = 0;
        r.cells[3].text = String::new();
        r.cells[4].text = "z".into();
        assert_eq!(r.text(), "a bz");
        let d = dump(&["", "x", "", ""], &[]);
        assert_eq!(d.plain_text(), "\nx");
    }

    #[test]
    fn grid_dump_implements_serde() {
        // GridDump crosses a process boundary in the reference tool.
        fn assert_serde<T: Serialize + for<'de> Deserialize<'de>>() {}
        assert_serde::<GridDump>();
    }
}
