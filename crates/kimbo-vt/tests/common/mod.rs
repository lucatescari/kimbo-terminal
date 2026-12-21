//! Helpers shared by the `ghostty_terminal_edit*` test files.
//!
//! Ghostty's tests call `Terminal` methods; these build the escape sequence
//! each call stands for: `setCursorPos(r, c)` is `CSI r;c H`,
//! `setTopAndBottomMargin(t, b)` is `CSI t;b r`, `setLeftAndRightMargin(l, r)`
//! is `CSI l;r s` with DECLRMM (`CSI ? 69 h`) on, and so on.
//!
//! Ghostty's tests build terminals with its library defaults, where mode
//! 2027 (grapheme clustering) is off; so do these
//! ([`GraphemeWidthMethod::Legacy`]). Kimbo's own default turns it on, as
//! the Ghostty app does. Ghostty's `Terminal.init` also starts with
//! `shell_redraws_prompt = .true` (libghostty-vt's C API and Kimbo's
//! default turn it off), so these turn it on.

#![allow(
    dead_code,
    reason = "shared by many test binaries, each uses part of it"
)]

use kimbo_vt::osc::Redraw;
use kimbo_vt::Color;
use kimbo_vt::{Config, Damage, GraphemeWidthMethod, Terminal};

pub const RED_BG: &[u8] = b"\x1b[48;2;255;0;0m";

pub fn term(cols: u16, rows: u16) -> Terminal {
    Terminal::new(
        cols,
        rows,
        Config {
            grapheme_width_method: GraphemeWidthMethod::Legacy,
            shell_redraws_prompt: Redraw::True,
            ..Config::default()
        },
    )
}

/// A terminal that keeps no scrollback (Ghostty's `max_scrollback_bytes = 0`).
// The struct update keeps this working when `Config` gains fields.
pub fn term_no_scrollback(cols: u16, rows: u16) -> Terminal {
    Terminal::new(
        cols,
        rows,
        Config {
            scrollback_lines: 0,
            grapheme_width_method: GraphemeWidthMethod::Legacy,
            shell_redraws_prompt: Redraw::True,
            ..Config::default()
        },
    )
}

/// The active area as text (Ghostty's `plainString`).
pub fn plain(t: &Terminal) -> String {
    t.dump().plain_text()
}

/// Scrollback and active area as text (Ghostty's `.screen` dump): rows
/// joined with `\n`, trailing empty rows dropped.
pub fn screen_text(t: &Terminal) -> String {
    let d = t.dump();
    let mut lines: Vec<String> = d
        .scrollback
        .iter()
        .chain(d.active.iter())
        .map(|r| r.text())
        .collect();
    while lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    lines.join("\n")
}

pub fn cursor(t: &Terminal) -> (u16, u16) {
    let c = t.cursor();
    (c.x, c.y)
}

/// `t.setCursorPos(row, col)`, 1-based.
pub fn pos(t: &mut Terminal, row: u16, col: u16) {
    t.feed(format!("\x1b[{row};{col}H").as_bytes());
}

/// `t.setTopAndBottomMargin(top, bottom)`, 1-based, 0 meaning default.
pub fn tb(t: &mut Terminal, top: u16, bottom: u16) {
    t.feed(format!("\x1b[{top};{bottom}r").as_bytes());
}

/// Turn DECLRMM (mode 69) on.
pub fn lr_on(t: &mut Terminal) {
    t.feed(b"\x1b[?69h");
}

/// `t.setLeftAndRightMargin(left, right)`, 1-based, 0 meaning default.
pub fn lr(t: &mut Terminal, left: u16, right: u16) {
    t.feed(format!("\x1b[{left};{right}s").as_bytes());
}

/// Turn origin mode (DECOM) on.
pub fn origin_on(t: &mut Terminal) {
    t.feed(b"\x1b[?6h");
}

/// Print `text` the way `printString` does: `\n` is CR LF.
pub fn print_string(t: &mut Terminal, text: &str) {
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            t.feed(b"\r\n");
        }
        t.feed(line.as_bytes());
    }
}

/// Forget the damage so far (Ghostty's `clearDirty`).
pub fn clear_dirty(t: &mut Terminal) {
    t.take_damage();
}

/// Whether active row `y` is damaged in `d`. A `Full` damage covers every
/// row.
pub fn is_dirty(d: &Damage, y: u16) -> bool {
    match d {
        Damage::Full => true,
        Damage::Rows(rows) => rows.contains(&y),
    }
}

/// Asserts that cells `xs` of active row `y` are blank with a red background.
pub fn assert_red_blank(t: &Terminal, y: usize, xs: std::ops::Range<usize>) {
    let d = t.dump();
    for x in xs {
        let cell = &d.active[y].cells[x];
        assert_eq!(cell.text, "", "row {y} col {x}");
        assert_eq!(cell.style.bg, Color::Rgb(0xFF, 0, 0), "row {y} col {x}");
        assert_eq!(cell.style.fg, Color::Default, "only the background is kept");
    }
}

/// Asserts that cells `xs` of active row `y` are blank with no style.
pub fn assert_plain_blank(t: &Terminal, y: usize, xs: std::ops::Range<usize>) {
    let d = t.dump();
    for x in xs {
        let cell = &d.active[y].cells[x];
        assert_eq!(cell.text, "", "row {y} col {x}");
        assert_eq!(cell.style.bg, Color::Default, "row {y} col {x}");
    }
}
