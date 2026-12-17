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
//! * Hyperlinks: the URI comes from `hyperlink_uri`. The grid API has no
//!   link id, so the explicit id is read from Ghostty's VT formatter, which
//!   opens each link with `OSC 8 ; id=<id> ; <uri>` (or `OSC 8 ; ; <uri>`
//!   for an implicit id): the row is formatted from its first column to the
//!   linked cell and the last OSC 8 in that output is the cell's link. The
//!   cursor's open link is what the formatter's hyperlink extra adds after
//!   the content. The formatter writes no link for a cell without text, so
//!   `GridDump` carries the id only for cells with text. Implicit ids are not compared (they are internal
//!   counters; the formatter does not show them).
//! * OSC 133: the row mark (`semantic_prompt`) and the cell content kind
//!   (`semantic_content`) map one to one.
//!
//! Not compared, because `GridDump` does not carry them yet: the protected
//! flag, Kitty images, the pending-wrap state, and the cursor's OSC 133
//! state. Every field `GridDump` has is read from Ghostty's public API.

use kimbo_vt::{Color, SemanticContent, Style, StyleFlags, Underline};
use kimbo_vt::PromptKind;
use kimbo_vt::{CursorState, CursorStyle, DumpCell, DumpRow, GridDump, Rgb};
use libghostty_vt::color::Rgb as GRgb;
use libghostty_vt::effect::{
    ConformanceLevel, DeviceAttributeFeature, DeviceAttributes as GAttributes, DeviceType,
    PrimaryDeviceAttributes, SecondaryDeviceAttributes, TertiaryDeviceAttributes,
};
use libghostty_vt::error::Error;
use libghostty_vt::fmt::{Extras, Format, Formatter};
use libghostty_vt::grid_ref::GridRef;
use libghostty_vt::mode::Mode;
use libghostty_vt::point::{Coordinate, Point};
use libghostty_vt::report::{ColorScheme as GScheme, SizeReportSize};
use libghostty_vt::screen::{
    CellContentTag, CellSemanticContent, CellWide, RowSemanticPrompt, Screen,
};
use libghostty_vt::selection::Selection;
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

/// What Ghostty asks its embedder for while it answers queries (its effect
/// callbacks), set from the test. The defaults are an embedder that answers
/// nothing special: libghostty's own device attributes and version, no
/// answerback, no colour scheme, 0x0 pixel cells.
#[derive(Default)]
struct Host {
    cols: u16,
    rows: u16,
    cell: (u32, u32),
    scheme: Option<GScheme>,
    xtversion: Option<&'static str>,
    attributes: Option<GAttributes>,
    enquiry: Option<&'static str>,
    holds: Vec<bool>,
}

/// A Ghostty terminal, for the differential tests and the benchmarks.
pub struct GhosttyTerminal {
    term: Terminal<'static, 'static>,
    /// Bytes Ghostty wrote back to the pty (query replies).
    pty: Rc<RefCell<Vec<u8>>>,
    host: Rc<RefCell<Host>>,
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
        let host = Rc::new(RefCell::new(Host {
            cols,
            rows,
            ..Host::default()
        }));
        let h = Rc::clone(&host);
        term.on_size(move |_| {
            let h = h.borrow();
            Some(SizeReportSize {
                rows: h.rows,
                columns: h.cols,
                cell_width: h.cell.0,
                cell_height: h.cell.1,
            })
        })
        .expect("size callback");
        let h = Rc::clone(&host);
        term.on_color_scheme(move |_| h.borrow().scheme)
            .expect("colour scheme callback");
        let h = Rc::clone(&host);
        term.on_device_attributes(move |_| h.borrow().attributes)
            .expect("device attributes callback");
        let h = Rc::clone(&host);
        term.on_xtversion(move |_| h.borrow().xtversion)
            .expect("xtversion callback");
        let h = Rc::clone(&host);
        term.on_enquiry(move |_| h.borrow().enquiry)
            .expect("enquiry callback");
        let h = Rc::clone(&host);
        term.on_render_hold(move |_, held| h.borrow_mut().holds.push(held))
            .expect("render hold callback");
        GhosttyTerminal { term, pty, host }
    }

    /// Tell Ghostty the size of a cell, as its embedder would (the size
    /// callback). `resize_with_cell_size` sets it too.
    pub fn set_cell_size(&mut self, width: u32, height: u32) {
        self.host.borrow_mut().cell = (width, height);
    }

    /// The colour scheme the embedder reports (`None` answers nothing).
    pub fn set_color_scheme(&mut self, scheme: Option<kimbo_vt::ColorScheme>) {
        self.host.borrow_mut().scheme = scheme.map(|s| match s {
            kimbo_vt::ColorScheme::Light => GScheme::Light,
            kimbo_vt::ColorScheme::Dark => GScheme::Dark,
        });
    }

    /// The XTVERSION string the embedder gives (`None` leaves Ghostty's
    /// `libghostty`). Leaks the string: test code.
    pub fn set_xtversion(&mut self, version: Option<&str>) {
        self.host.borrow_mut().xtversion =
            version.map(|v| &*Box::leak(v.to_string().into_boxed_str()));
    }

    /// The ENQ answerback the embedder gives.
    pub fn set_enquiry(&mut self, answer: Option<&str>) {
        self.host.borrow_mut().enquiry =
            answer.map(|v| &*Box::leak(v.to_string().into_boxed_str()));
    }

    /// The device attributes the embedder gives (`None` is Ghostty's
    /// defaults).
    pub fn set_device_attributes(&mut self, attrs: Option<&kimbo_vt::DeviceAttributes>) {
        self.host.borrow_mut().attributes = attrs.map(|a| {
            let features: Vec<DeviceAttributeFeature> = a
                .features
                .iter()
                .map(|&f| DeviceAttributeFeature(f))
                .collect();
            GAttributes {
                primary: PrimaryDeviceAttributes::new(
                    ConformanceLevel(a.conformance_level),
                    &features,
                ),
                secondary: SecondaryDeviceAttributes {
                    device_type: DeviceType(a.device_type),
                    firmware_version: a.firmware_version,
                    rom_cartridge: a.rom_cartridge,
                },
                tertiary: TertiaryDeviceAttributes { unit_id: a.unit_id },
            }
        });
    }

    /// Turn the `CSI 21 t` title report on or off.
    pub fn set_title_report(&mut self, enabled: bool) {
        self.term
            .set_title_report_enabled(enabled)
            .expect("title report option");
    }

    /// The render holds Ghostty reported since the last call (`true` begins
    /// one, `false` ends it).
    pub fn take_holds(&mut self) -> Vec<bool> {
        std::mem::take(&mut self.host.borrow_mut().holds)
    }

    /// The grid size in pixels as Ghostty tracks it, `(width, height)`.
    pub fn pixel_size(&self) -> (u32, u32) {
        (
            self.term.width_px().expect("width px"),
            self.term.height_px().expect("height px"),
        )
    }

    /// Resize with a cell size in pixels (the form the C API always uses).
    pub fn resize_with_cell_size(&mut self, cols: u16, rows: u16, cw: u32, ch: u32) {
        let result = self.term.resize(cols, rows, cw, ch);
        if cols != 0 && rows != 0 {
            result.expect("ghostty_terminal_resize");
            let mut h = self.host.borrow_mut();
            h.cols = cols;
            h.rows = rows;
            h.cell = (cw, ch);
        }
    }

    /// The libghostty-vt terminal, for the input encoders' options
    /// (`set_options_from_terminal`) and state getters.
    pub fn terminal(&self) -> &Terminal<'static, 'static> {
        &self.term
    }

    /// Paste `text` as `text/plain` through Ghostty's terminal paste (with
    /// its default options). `Err(Rejected)` means Ghostty judged the text
    /// unsafe for the terminal's mode; the bytes it writes go to
    /// [`GhosttyTerminal::take_pty_output`].
    pub fn paste_text(&mut self, text: &[u8]) -> libghostty_vt::error::Result<bool> {
        use libghostty_vt::effect::ClipboardMime;
        let mime = ClipboardMime::new(b"text/plain");
        self.term
            .paste(libghostty_vt::paste::Options::new(), &[mime], |_, w| {
                w.write_all(text)
            })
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
    /// on, the alternate never does). The cell size in pixels stays what
    /// `set_cell_size` last set (0 if never set), which only affects pixel
    /// reports. Ghostty rejects a zero dimension
    /// without changing anything, as kimbo-vt ignores it.
    pub fn resize(&mut self, cols: u16, rows: u16) {
        let cell = self.host.borrow().cell;
        self.resize_with_cell_size(cols, rows, cell.0, cell.1);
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
    let cursor_link = cursor_hyperlink(term);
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
        cursor_hyperlink: cursor_link.as_ref().map(|(_, uri)| uri.clone()),
        cursor_hyperlink_id: cursor_link.and_then(|(id, _)| id),
    }
}

/// VT formatter output for `term`, the range `sel` or the whole screen,
/// untrimmed, with `extras`.
fn format_vt(
    term: &Terminal<'static, 'static>,
    sel: Option<Selection<'_>>,
    extras: Extras,
) -> Vec<u8> {
    let mut f = Formatter::new(term).expect("formatter");
    f.set_format(Format::Vt)
        .expect("format")
        .set_trim(false)
        .expect("trim")
        .set_extras(extras)
        .expect("extras")
        .set_selection(sel)
        .expect("selection");
    f.format_alloc(None).expect("format").to_vec()
}

/// The last OSC 8 in `vt` that opens a link, as `(explicit id, uri)`
/// (the formatter closes an open link at the end of its output).
fn last_osc8(vt: &[u8]) -> Option<(Option<String>, String)> {
    let mut last = None;
    let mut rest = vt;
    while let Some(i) = rest.windows(4).position(|w| w == b"\x1b]8;") {
        rest = &rest[i + 4..];
        let end = rest.windows(2).position(|w| w == b"\x1b\\")?;
        let body = String::from_utf8_lossy(&rest[..end]).into_owned();
        rest = &rest[end + 2..];
        let Some((params, uri)) = body.split_once(';') else {
            continue;
        };
        if !uri.is_empty() {
            let id = params.strip_prefix("id=").map(str::to_owned);
            last = Some((id, uri.to_owned()));
        }
    }
    last
}

/// The link the cursor writes with: what the hyperlink extra appends.
fn cursor_hyperlink(term: &Terminal<'static, 'static>) -> Option<(Option<String>, String)> {
    let plain = format_vt(term, None, Extras::NONE);
    let with = format_vt(term, None, Extras::HYPERLINK);
    assert!(with.starts_with(&plain), "the hyperlink extra only appends");
    last_osc8(&with[plain.len()..])
}

/// The explicit id of the link on cell `(x, y)` (screen coordinates).
fn cell_link_id(term: &Terminal<'static, 'static>, x: u16, y: u32) -> Option<String> {
    let at = |x: u16| {
        term.grid_ref(Point::Screen(Coordinate { x, y }))
            .expect("grid ref")
    };
    let sel = Selection::new(term, at(0), at(x), false);
    let out = format_vt(term, Some(sel), Extras::NONE);
    let (id, _) = last_osc8(&out).unwrap_or_else(|| {
        panic!(
            "no OSC 8 before linked cell ({x}, {y}): {:?}",
            String::from_utf8_lossy(&out)
        )
    });
    id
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
    let cells = (0..cols)
        .map(|x| {
            let mut cell = dump_cell(&at(x));
            if cell.hyperlink.is_some() && !cell.text.is_empty() {
                cell.hyperlink_id = cell_link_id(term, x, y);
            }
            cell
        })
        .collect();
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
        hyperlink_id: None,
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
