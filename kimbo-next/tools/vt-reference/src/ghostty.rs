//! Ghostty's engine through libghostty-vt, and its state as a [`GridDump`].
//!
//! Cells, rows and styles are read through the grid reference API (it
//! reaches scrollback, which the render state does not); the cursor shape and
//! blink through the render state. Where Ghostty represents something
//! differently from `GridDump`'s conventions (see `kimbo_vt::dump`), the
//! converter normalises it here, never by changing kimbo-vt's output:
//!
//! * A blank cell that only carries a background is a cell whose content is
//!   a background colour (content tag `BgColorPalette` / `BgColorRgb`) with
//!   the default style. It becomes an empty cell whose style has only `bg`.
//! * An empty cell has codepoint 0 and becomes `""`.
//! * Spacer tails and spacer heads (codepoint 0) become width 0, wide cells
//!   width 2, as `GridDump` defines.
//! * Colours: Ghostty's "unset" is `Color::Default`; palette and RGB map
//!   one to one.
//! * Cursor shape: `BlockHollow` is the block cursor drawn unfocused, which
//!   kimbo-vt leaves to the renderer, so it reads as `Block`.
//! * Colours: cells keep palette indices in both engines, so nothing is
//!   resolved per cell. The palette is the terminal's current 256 colours
//!   (`color_palette`), and foreground, background and cursor colour are the
//!   effective colours (`fg_color`, `bg_color`, `cursor_color`: the OSC
//!   override, else the default, else `None`). Ghostty has no built-in
//!   default for those three and neither has kimbo-vt, so both read `None`
//!   until a program or the app sets one.
//! * Title and pwd are bytes in Ghostty; they are read as UTF-8 (lossy), and
//!   an empty pwd is `None`.
//!
//! * Hyperlinks are compared by URI (`hyperlink_uri`); libghostty-vt does
//!   not expose a link's id, explicit or implicit, so two links with the
//!   same URI and different ids read the same here.
//! * OSC 133: the row mark (`semantic_prompt`) and the cell content kind
//!   (`semantic_content`) map one to one.
//!
//! Not compared, because `GridDump` does not carry them yet: the protected
//! flag, Kitty images, the pending-wrap state, and the cursor's OSC 133
//! state. Every field `GridDump` has is read from Ghostty's public API.

use kimbo_vt::storage::cell::{Color, SemanticContent, Style, StyleFlags, Underline};
use kimbo_vt::storage::row::PromptKind;
use kimbo_vt::{CursorState, CursorStyle, DumpCell, DumpRow, GridDump, Rgb};
use libghostty_vt::color::Rgb as GRgb;
use libghostty_vt::error::Error;
use libghostty_vt::grid_ref::GridRef;
use libghostty_vt::mode::Mode;
use libghostty_vt::point::{Coordinate, Point};
use libghostty_vt::screen::{
    CellContentTag, CellSemanticContent, CellWide, RowSemanticPrompt, Screen,
};
use libghostty_vt::style::{StyleColor, Underline as GUnderline};
use libghostty_vt::terminal::CursorStyle as GCursorStyle;
use libghostty_vt::{RenderState, Terminal};
use std::cell::RefCell;
use std::rc::Rc;

/// The libghostty-vt version the reference was built from, e.g. `"1.0.2"`.
pub fn ghostty_version() -> String {
    use libghostty_vt::build_info::{major_version, minor_version, patch_version};
    format!(
        "{}.{}.{}",
        major_version().expect("major"),
        minor_version().expect("minor"),
        patch_version().expect("patch")
    )
}

/// A Ghostty terminal, for the differential tests and the benchmarks.
pub struct GhosttyTerminal {
    term: Terminal<'static, 'static>,
    /// Bytes Ghostty wrote back to the pty (query replies).
    pty: Rc<RefCell<Vec<u8>>>,
}

impl GhosttyTerminal {
    /// A terminal of `cols` x `rows` keeping `scrollback` lines of history.
    /// The byte limit is lifted so the line limit is the one that applies,
    /// as in kimbo-vt.
    pub fn new(cols: u16, rows: u16, scrollback: usize) -> Self {
        let mut term = Terminal::new(cols, rows).expect("ghostty_terminal_new");
        term.set_scrollback_max_bytes(Some(usize::MAX))
            .expect("scrollback bytes");
        term.set_scrollback_max_lines(Some(scrollback))
            .expect("scrollback lines");
        // The Ghostty app's default `grapheme-width-method = unicode` makes
        // mode 2027 on by default (and after RIS); kimbo-vt's default
        // `GraphemeWidthMethod::Unicode` matches it. The library alone
        // starts with it off.
        term.set_default_mode(Mode::GRAPHEME_CLUSTER, true)
            .expect("grapheme cluster default");
        let pty = Rc::new(RefCell::new(Vec::new()));
        let sink = Rc::clone(&pty);
        term.on_pty_write(move |_term, bytes| sink.borrow_mut().extend_from_slice(bytes))
            .expect("pty write callback");
        GhosttyTerminal { term, pty }
    }

    /// The bytes Ghostty wrote to the pty since the last call.
    pub fn take_pty_output(&mut self) -> Vec<u8> {
        std::mem::take(&mut *self.pty.borrow_mut())
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        self.term.vt_write(bytes);
    }

    /// Resize the grid through `ghostty_terminal_resize` (Ghostty's
    /// `Terminal.resize`: the primary screen reflows while wraparound is
    /// on, the alternate never does). The cell size in pixels is left at 0,
    /// which only affects pixel reports. Ghostty rejects a zero dimension
    /// without changing anything, as kimbo-vt ignores it.
    pub fn resize(&mut self, cols: u16, rows: u16) {
        let result = self.term.resize(cols, rows, 0, 0);
        if cols != 0 && rows != 0 {
            result.expect("ghostty_terminal_resize");
        }
    }

    /// Physical memory Ghostty's pages use, both screens, as its
    /// `MEMORY_USAGE` query reports it (`resident_bytes`). Page-granular: it
    /// counts whole pages, including unused rows in the last page.
    pub fn resident_bytes(&self) -> u64 {
        let m = self.term.memory_usage().expect("memory usage");
        m.primary.resident_bytes + m.alternate.resident_bytes
    }

    /// Compress every eligible scrollback page (Ghostty's cold-scrollback
    /// compression) and return whether the platform supports it.
    pub fn compress_all(&mut self) -> bool {
        use libghostty_vt::terminal::{CompressionMode, CompressionResult};
        let result = self.term.compress(CompressionMode::Full).expect("compress");
        result != CompressionResult::Unsupported
    }

    pub fn scrollback_rows(&self) -> usize {
        self.term.scrollback_rows().expect("scrollback rows")
    }

    pub fn dump(&self) -> GridDump {
        dump(&self.term)
    }

    /// The cursor position, `(x, y)`, without building a dump.
    pub fn cursor(&self) -> (u16, u16) {
        (
            self.term.cursor_x().expect("cursor x"),
            self.term.cursor_y().expect("cursor y"),
        )
    }
}

/// Ghostty's dump after feeding `bytes` to a fresh terminal.
pub fn ghostty_dump(cols: u16, rows: u16, scrollback: usize, bytes: &[u8]) -> GridDump {
    let mut t = GhosttyTerminal::new(cols, rows, scrollback);
    t.feed(bytes);
    t.dump()
}

fn dump(term: &Terminal<'static, 'static>) -> GridDump {
    let cols = term.cols().expect("cols");
    let rows = term.rows().expect("rows");
    let total = term.total_rows().expect("total rows");
    let first_active = total - usize::from(rows);

    let mut all: Vec<DumpRow> = (0..total).map(|y| dump_row(term, cols, y as u32)).collect();
    let active = all.split_off(first_active);

    let mut render = RenderState::new().expect("render state");
    let snapshot = render.update(term).expect("render update");
    let style = match snapshot.cursor_visual_style().expect("cursor style") {
        GCursorStyle::Bar => CursorStyle::Bar,
        GCursorStyle::Underline => CursorStyle::Underline,
        GCursorStyle::Block | GCursorStyle::BlockHollow => CursorStyle::Block,
        other => panic!("unknown Ghostty cursor style {other:?}"),
    };
    let cursor = CursorState {
        x: term.cursor_x().expect("cursor x"),
        y: term.cursor_y().expect("cursor y"),
        visible: term.is_cursor_visible().expect("cursor visible"),
        style,
        blinking: snapshot.cursor_blinking().expect("cursor blinking"),
    };

    let pwd = String::from_utf8_lossy(term.pwd().expect("pwd")).into_owned();
    GridDump {
        cols,
        rows,
        active,
        scrollback: all,
        cursor,
        alt_screen: term.active_screen().expect("screen") == Screen::Alternate,
        title: String::from_utf8_lossy(term.title().expect("title")).into_owned(),
        cwd: (!pwd.is_empty()).then_some(pwd),
        palette: term
            .color_palette()
            .expect("palette")
            .0
            .iter()
            .map(|c| rgb(*c))
            .collect(),
        foreground: term.fg_color().expect("fg color").map(rgb),
        background: term.bg_color().expect("bg color").map(rgb),
        cursor_color: term.cursor_color().expect("cursor color").map(rgb),
    }
}

fn rgb(c: GRgb) -> Rgb {
    Rgb::new(c.r, c.g, c.b)
}

fn dump_row(term: &Terminal<'static, 'static>, cols: u16, y: u32) -> DumpRow {
    let at = |x: u16| {
        term.grid_ref(Point::Screen(Coordinate { x, y }))
            .expect("grid ref")
    };
    let row = at(0).row().expect("row");
    let soft_wrapped = row.is_wrapped().expect("wrap");
    let wrap_continuation = row.is_wrap_continuation().expect("wrap continuation");
    let prompt = match row.semantic_prompt().expect("semantic prompt") {
        RowSemanticPrompt::None => PromptKind::None,
        RowSemanticPrompt::Prompt => PromptKind::Prompt,
        RowSemanticPrompt::Continuation => PromptKind::PromptContinuation,
    };
    let cells = (0..cols).map(|x| dump_cell(&at(x))).collect();
    DumpRow {
        cells,
        soft_wrapped,
        wrap_continuation,
        prompt,
    }
}

fn dump_cell(r: &GridRef<'_>) -> DumpCell {
    let cell = r.cell().expect("cell");
    let width = match cell.wide().expect("wide") {
        CellWide::Narrow => 1,
        CellWide::Wide => 2,
        CellWide::SpacerTail | CellWide::SpacerHead => 0,
    };
    let style = match cell.content_tag().expect("content tag") {
        // A blank cell holding only a background colour.
        CellContentTag::BgColorPalette => Style {
            bg: Color::Palette(cell.bg_color_palette().expect("bg palette").0),
            ..Style::default()
        },
        CellContentTag::BgColorRgb => {
            let c = cell.bg_color_rgb().expect("bg rgb");
            Style {
                bg: Color::Rgb(c.r, c.g, c.b),
                ..Style::default()
            }
        }
        CellContentTag::Codepoint | CellContentTag::CodepointGrapheme => {
            style(r.style().expect("style"))
        }
    };
    let text = if cell.has_text().expect("has text") {
        graphemes(r)
    } else {
        String::new()
    };
    let hyperlink = cell
        .has_hyperlink()
        .expect("has hyperlink")
        .then(|| hyperlink(r));
    let semantic = match cell.semantic_content().expect("semantic content") {
        CellSemanticContent::Output => SemanticContent::Output,
        CellSemanticContent::Input => SemanticContent::Input,
        CellSemanticContent::Prompt => SemanticContent::Prompt,
    };
    DumpCell {
        text,
        width,
        style,
        hyperlink,
        semantic,
    }
}

fn graphemes(r: &GridRef<'_>) -> String {
    let mut buf = vec!['\0'; 8];
    loop {
        match r.graphemes(&mut buf) {
            Ok(n) => return buf[..n].iter().collect(),
            Err(Error::OutOfSpace { required }) => buf.resize(required.max(buf.len() * 2), '\0'),
            Err(e) => panic!("graphemes: {e:?}"),
        }
    }
}

fn hyperlink(r: &GridRef<'_>) -> String {
    let mut buf = vec![0u8; 256];
    loop {
        match r.hyperlink_uri(&mut buf) {
            Ok(n) => return String::from_utf8_lossy(&buf[..n]).into_owned(),
            Err(Error::OutOfSpace { required }) => buf.resize(required.max(buf.len() * 2), 0),
            Err(e) => panic!("hyperlink: {e:?}"),
        }
    }
}

fn style(s: libghostty_vt::style::Style) -> Style {
    let mut flags = StyleFlags::empty();
    flags.set(StyleFlags::BOLD, s.bold);
    flags.set(StyleFlags::FAINT, s.faint);
    flags.set(StyleFlags::ITALIC, s.italic);
    flags.set(StyleFlags::BLINK, s.blink);
    flags.set(StyleFlags::INVERSE, s.inverse);
    flags.set(StyleFlags::INVISIBLE, s.invisible);
    flags.set(StyleFlags::STRIKETHROUGH, s.strikethrough);
    flags.set(StyleFlags::OVERLINE, s.overline);
    Style {
        fg: color(s.fg_color),
        bg: color(s.bg_color),
        underline_color: color(s.underline_color),
        underline: match s.underline {
            GUnderline::None => Underline::None,
            GUnderline::Single => Underline::Single,
            GUnderline::Double => Underline::Double,
            GUnderline::Curly => Underline::Curly,
            GUnderline::Dotted => Underline::Dotted,
            GUnderline::Dashed => Underline::Dashed,
            other => panic!("unknown Ghostty underline {other:?}"),
        },
        flags,
    }
}

fn color(c: StyleColor) -> Color {
    match c {
        StyleColor::None => Color::Default,
        StyleColor::Palette(i) => Color::Palette(i.0),
        StyleColor::Rgb(c) => Color::Rgb(c.r, c.g, c.b),
    }
}
