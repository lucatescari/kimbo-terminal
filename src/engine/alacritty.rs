//! [`AlacrittyEngine`]: alacritty_terminal 0.26 behind the
//! [`TerminalEngine`] trait. The safety net: it exists so the rewrite is
//! not blocked if kimbo-vt misses its targets, and so spike 1b can measure
//! both engines. Built only with the `engine-alacritty` feature.
//!
//! What it does not have, and says so in [`EngineCaps`]: stable row ids,
//! prompt marks (OSC 133), OSC 7 and history compression. Keys, pastes and
//! mouse reports go through Kimbo's shared encoders with the modes
//! alacritty's `TermMode` tracks; alacritty has no key encoder of its own.
//!
//! # Row ids
//!
//! alacritty_terminal gives rows no identity, so every [`read_row`] fills
//! [`RenderRow::id`] with a fresh number: two reads of the same row never
//! share an id. A renderer cache keyed by row id never hits for this
//! engine, which costs redraws but never shows a stale row.
//!
//! [`row_id_at`] (what selection and find hold on to) names a row by its
//! place instead: `RowId(epoch << ROW_BITS | (history + y))`. The epoch
//! grows at every change that can move rows: a feed after which alacritty
//! reports full damage (it does for every scroll, a screen switch and a
//! clear) or the history size changed, a synchronized update ending with
//! the same effect, a resize, and a screen switch. [`row_y`] resolves only
//! ids of the current epoch. So this engine's ids stop resolving at the
//! next such change instead of following the row into history (decision
//! 24): a selection or find match on it ends there. Clearing the buffer
//! reaches the engine as output and moves the epoch through the same
//! checks. alacritty's full damage stays set until [`take_damage`] resets
//! it, so an id taken after a scroll stops resolving at the next feed even
//! when that feed moved no rows, until the app takes the damage: this fails
//! safe (the id ends early, it never names another row).
//!
//! The epoch is a `u64` and takes the top `EPOCH_BITS` (40) of the id, the
//! row index the low `ROW_BITS` (24). Ids never repeat: once the epoch has
//! used every value the id can hold, or a row index does not fit,
//! `row_id_at` gives `None` instead of an id an old one could equal.
//!
//! [`row_id_at`]: TerminalEngine::row_id_at
//! [`row_y`]: TerminalEngine::row_y
//! [`take_damage`]: TerminalEngine::take_damage
//!
//! # Link ids
//!
//! alacritty keeps an OSC 8 link on each cell it covers. The engine gives
//! each distinct link (alacritty's id and URI) a `u32` the first time a
//! read meets it, kept in a table behind a `RefCell` (a read is `&self`).
//! When the table has doubled since the last pass (and holds at least
//! [`MIN_LINK_PRUNE`] links), the next read drops the links no cell of the
//! active screen and its history holds any more. alacritty does not expose
//! the inactive screen, so a link only on that screen is dropped too and
//! gets a new id when it is read again.
//!
//! # Synchronized output
//!
//! alacritty buffers a synchronized update (mode 2026) inside its parser
//! and ends it on `ESC [ ? 2026 l`, or after its own 150 ms timeout, which
//! its event loop drives from outside. This engine checks that deadline at
//! the start of every trait call, reads included, and ends the hold once
//! it has passed. So a hold with no further output ends at the first call
//! after 150 ms, well within the renderer's 1 s, without a tick method.
//!
//! [`read_row`]: TerminalEngine::read_row

use std::cell::{Cell as StdCell, RefCell};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::grid::{Dimensions, Row};
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::{Cell, Flags, Hyperlink};
use alacritty_terminal::term::{ClipboardType, Config, Osc52, Term, TermMode};
use alacritty_terminal::vte::ansi::{
    self, CursorShape as AnsiCursorShape, NamedColor, Processor, StdSyncHandler,
};

use super::kimbo::DEFAULT_CELL_PX;
use super::{
    encode_key_legacy, encode_mouse_with, encode_paste_with, CellText, CellWidth, ClipboardKind,
    Color, CursorShape, EngineCaps, EngineColors, EngineCursor, EngineDamage, EngineEvent,
    EngineResolvedColors, KeyInput, LegacyKeyModes, MouseFormat, MouseInput, MouseTracking,
    RenderCell, RenderRow, Rgb, RowId, Style, StyleFlags, TerminalEngine, Underline,
};

/// Bits of a row id that hold the row index (history plus screen row): 16
/// million rows, far beyond any scrollback.
const ROW_BITS: u32 = 24;
/// Bits of a row id that hold the epoch.
const EPOCH_BITS: u32 = 64 - ROW_BITS;

/// The link table is pruned only once it holds at least this many links.
pub const MIN_LINK_PRUNE: usize = 1024;

/// alacritty's index of the default foreground, background and cursor
/// colours in `Term::colors()` and colour requests (OSC 10, 11, 12).
const FG: usize = NamedColor::Foreground as usize;
const BG: usize = NamedColor::Background as usize;
const CURSOR: usize = NamedColor::Cursor as usize;

/// Collects alacritty's events. The `Term` owns the listener, so the
/// engine keeps the other end of the queue and drains it after each call.
#[derive(Clone, Default)]
struct Listener(Arc<Mutex<Vec<Event>>>);

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(event);
    }
}

impl Listener {
    fn take(&self) -> Vec<Event> {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

/// The grid size alacritty's constructor and `resize` take.
struct Size {
    cols: usize,
    rows: usize,
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.rows
    }
    fn screen_lines(&self) -> usize {
        self.rows
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

/// The terminal and its parser: behind a `RefCell` so a read can end an
/// expired synchronized update first.
struct Core {
    term: Term<Listener>,
    parser: Processor<StdSyncHandler>,
    /// The row id epoch (see the module docs).
    epoch: u64,
    /// The history size and screen at the last epoch check.
    seen_history: usize,
    seen_alt: bool,
}

impl Core {
    /// End the synchronized update if its deadline has passed.
    fn settle(&mut self) {
        if let Some(deadline) = self.parser.sync_timeout().sync_timeout() {
            if Instant::now() >= deadline {
                self.parser.stop_sync(&mut self.term);
                self.check_epoch();
            }
        }
    }

    /// Start a new row id epoch if the grid changed in a way that can move
    /// rows since the last check. Reading the damage keeps it: it builds up
    /// until `take_damage` resets it.
    fn check_epoch(&mut self) {
        let history = self.term.grid().history_size();
        let alt = self.term.mode().contains(TermMode::ALT_SCREEN);
        let full = matches!(
            self.term.damage(),
            alacritty_terminal::term::TermDamage::Full
        );
        if full || history != self.seen_history || alt != self.seen_alt {
            self.new_epoch();
        }
    }

    fn new_epoch(&mut self) {
        self.epoch = self.epoch.saturating_add(1);
        self.seen_history = self.term.grid().history_size();
        self.seen_alt = self.term.mode().contains(TermMode::ALT_SCREEN);
    }

    fn held(&self) -> bool {
        self.parser.sync_timeout().sync_timeout().is_some()
    }
}

#[derive(Default)]
struct LinkIds {
    ids: HashMap<Hyperlink, u32>,
    next: u32,
    /// Prune when the table grows past this.
    prune_at: usize,
}

/// The alacritty config for a history limit and a default cursor (what
/// a program gets until it sets one, and what `CSI 0 SP q` returns to).
fn term_config(scrollback_lines: usize, cursor_default: ansi::CursorStyle) -> Config {
    Config {
        scrolling_history: scrollback_lines,
        default_cursor_style: cursor_default,
        // Clipboard reads reach the engine, which answers them empty
        // (ruling P6), instead of alacritty ignoring them and the
        // program waiting for a reply.
        osc52: Osc52::CopyPaste,
        // Keys use Kimbo's legacy table: no kitty keyboard protocol.
        kitty_keyboard: false,
        ..Config::default()
    }
}

/// alacritty_terminal as a [`TerminalEngine`].
pub struct AlacrittyEngine {
    core: RefCell<Core>,
    listener: Listener,
    links: RefCell<LinkIds>,
    next_row_id: StdCell<u64>,
    theme: EngineColors,
    cell_px: (u16, u16),
    pty_out: Vec<u8>,
    events: Vec<EngineEvent>,
    /// The program's colour changes as last seen, to raise
    /// [`EngineEvent::ColorsChanged`].
    seen_colors: [Option<ansi::Rgb>; 259],
    /// The hold as last reported with [`EngineEvent::RenderHold`].
    seen_hold: bool,
    /// The next [`TerminalEngine::take_damage`] is full: set by changes
    /// made through the grid, which alacritty's damage tracking misses.
    full_damage: bool,
    /// The history limit and default cursor last set: alacritty takes
    /// them together, as its `Config`.
    scrollback_lines: usize,
    cursor_default: ansi::CursorStyle,
}

impl AlacrittyEngine {
    /// A blank `cols` x `rows` terminal keeping `scrollback_lines` of
    /// history, with the built-in dark theme's colours.
    pub fn new(cols: u16, rows: u16, scrollback_lines: usize) -> Self {
        let cursor_default = ansi::CursorStyle::default();
        let config = term_config(scrollback_lines, cursor_default);
        let listener = Listener::default();
        let size = Size {
            cols: usize::from(cols.max(2)),
            rows: usize::from(rows.max(1)),
        };
        let term = Term::new(config, &size, listener.clone());
        AlacrittyEngine {
            core: RefCell::new(Core {
                term,
                parser: Processor::new(),
                epoch: 0,
                seen_history: 0,
                seen_alt: false,
            }),
            listener,
            links: RefCell::new(LinkIds {
                prune_at: MIN_LINK_PRUNE,
                ..LinkIds::default()
            }),
            next_row_id: StdCell::new(0),
            theme: EngineColors::default(),
            cell_px: DEFAULT_CELL_PX,
            pty_out: Vec::new(),
            events: Vec::new(),
            seen_colors: [None; 259],
            seen_hold: false,
            full_damage: false,
            scrollback_lines,
            cursor_default,
        }
    }

    /// Hands the history limit and default cursor to alacritty. It sends a
    /// title event for every new config, which is not a title change: the
    /// engine drops it.
    fn apply_options(&mut self) {
        self.drain();
        let config = term_config(self.scrollback_lines, self.cursor_default);
        self.core.get_mut().term.set_options(config);
        let _ = self.listener.take();
        self.full_damage = true;
    }

    /// Links in the id table (see the module docs), for tests.
    #[doc(hidden)]
    pub fn link_table_len(&self) -> usize {
        self.links.borrow().ids.len()
    }

    /// End an expired hold, then move alacritty's events into this
    /// engine's buffers: replies to `pty_out`, the rest to `events`.
    fn drain(&mut self) {
        self.core.get_mut().settle();
        for event in self.listener.take() {
            match event {
                Event::PtyWrite(text) => self.pty_out.extend_from_slice(text.as_bytes()),
                Event::ColorRequest(index, format) => {
                    let rgb = self.color_at(index);
                    let reply = format(ansi::Rgb {
                        r: rgb.r,
                        g: rgb.g,
                        b: rgb.b,
                    });
                    self.pty_out.extend_from_slice(reply.as_bytes());
                }
                // No clipboard read permission yet: an empty reply, as
                // kimbo-vt answers (ruling P6).
                Event::ClipboardLoad(_, format) => {
                    self.pty_out.extend_from_slice(format("").as_bytes());
                }
                Event::TextAreaSizeRequest(format) => {
                    let (cols, rows) = self.size();
                    let reply = format(WindowSize {
                        num_lines: rows,
                        num_cols: cols,
                        cell_width: self.cell_px.0,
                        cell_height: self.cell_px.1,
                    });
                    self.pty_out.extend_from_slice(reply.as_bytes());
                }
                Event::Title(title) => self.events.push(EngineEvent::Title(title)),
                Event::ResetTitle => self.events.push(EngineEvent::Title(String::new())),
                Event::ClipboardStore(kind, text) => self.events.push(EngineEvent::Clipboard {
                    kind: match kind {
                        ClipboardType::Clipboard => ClipboardKind::Standard,
                        ClipboardType::Selection => ClipboardKind::Selection,
                    },
                    data: text.into_bytes(),
                }),
                Event::Bell => self.events.push(EngineEvent::Bell),
                // Pointer shape, cursor blink, wake-ups and process events
                // have no consumer: the pane owns the process.
                Event::MouseCursorDirty
                | Event::CursorBlinkingChange
                | Event::Wakeup
                | Event::Exit
                | Event::ChildExit(_) => {}
            }
        }
        let core = self.core.get_mut();
        let colors = core.term.colors();
        let mut changed = false;
        for (i, seen) in self.seen_colors.iter_mut().enumerate() {
            if *seen != colors[i] {
                *seen = colors[i];
                changed = true;
            }
        }
        if changed {
            self.events.push(EngineEvent::ColorsChanged);
        }
        let held = core.held();
        if held != self.seen_hold {
            self.seen_hold = held;
            self.events.push(EngineEvent::RenderHold(held));
        }
    }

    /// The colour in effect at alacritty's colour index: the program's if
    /// it set one, else the theme's (the xterm cube and greyscale above
    /// 15).
    fn color_at(&self, index: usize) -> Rgb {
        if let Some(c) = self.core.borrow().term.colors()[index] {
            return Rgb::new(c.r, c.g, c.b);
        }
        match index {
            0..=15 => self.theme.ansi[index],
            16..=255 => xterm_color(index),
            FG => self.theme.foreground,
            BG => self.theme.background,
            CURSOR => self.theme.cursor,
            _ => self.theme.foreground,
        }
    }

    /// The id of `link` in this engine, given on first sight.
    fn link_id(&self, links: &mut LinkIds, link: Hyperlink) -> u32 {
        let next = &mut links.next;
        *links.ids.entry(link).or_insert_with(|| {
            let id = *next;
            *next = next.wrapping_add(1);
            id
        })
    }

    /// Drop the links no cell of the active screen holds any more, once
    /// the table has doubled since the last pass.
    fn prune_links(&self, term: &Term<Listener>) {
        let mut links = self.links.borrow_mut();
        if links.ids.len() < links.prune_at {
            return;
        }
        let grid = term.grid();
        let mut live = HashSet::new();
        for y in grid.topmost_line().0..=grid.bottommost_line().0 {
            let row = &grid[Line(y)];
            for x in 0..grid.columns() {
                if let Some(link) = row[Column(x)].hyperlink() {
                    live.insert(link);
                }
            }
        }
        links.ids.retain(|link, _| live.contains(link));
        links.prune_at = (links.ids.len() * 2).max(MIN_LINK_PRUNE);
    }

    fn fill_row(&self, row: &Row<Cell>, cols: usize, out: &mut RenderRow) {
        out.cells.clear();
        out.wrapped = cols > 0 && row[Column(cols - 1)].flags.contains(Flags::WRAPLINE);
        let mut links: Option<std::cell::RefMut<'_, LinkIds>> = None;
        for x in 0..cols {
            let cell = &row[Column(x)];
            let flags = cell.flags;
            let width =
                if flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                    CellWidth::Spacer
                } else if flags.contains(Flags::WIDE_CHAR) {
                    CellWidth::Wide
                } else {
                    CellWidth::Narrow
                };
            let zerowidth = cell.zerowidth().unwrap_or(&[]);
            let text = if width == CellWidth::Spacer {
                CellText::Empty
            } else if !zerowidth.is_empty() {
                let mut s = String::with_capacity(4 * (zerowidth.len() + 1));
                s.push(cell.c);
                s.extend(zerowidth);
                CellText::Cluster(s.into())
            } else if cell.c == ' ' || cell.c == '\t' || cell.c == '\0' {
                CellText::Empty
            } else {
                CellText::Char(cell.c)
            };
            let hyperlink = cell.hyperlink().map(|link| {
                let links = links.get_or_insert_with(|| self.links.borrow_mut());
                self.link_id(links, link)
            });
            out.cells.push(RenderCell {
                text,
                style: style(cell),
                width,
                hyperlink,
            });
        }
    }
}

/// The 256 xterm colours above the 16 ANSI ones: the 6x6x6 cube from 16,
/// the greyscale ramp from 232.
fn xterm_color(i: usize) -> Rgb {
    if i >= 232 {
        let v = (8 + 10 * (i - 232)) as u8;
        return Rgb::new(v, v, v);
    }
    let i = i - 16;
    let level = |n: usize| if n == 0 { 0 } else { (55 + 40 * n) as u8 };
    Rgb::new(level(i / 36), level((i / 6) % 6), level(i % 6))
}

/// A cell colour, unresolved like kimbo-vt's: default, palette index or
/// direct. alacritty's dim and bright variants of named colours are a
/// renderer choice, so they map back to the plain colour.
fn color(c: ansi::Color) -> Color {
    match c {
        ansi::Color::Spec(rgb) => Color::Rgb(rgb.r, rgb.g, rgb.b),
        ansi::Color::Indexed(i) => Color::Palette(i),
        ansi::Color::Named(n) => {
            let n = n as usize;
            match n {
                0..=15 => Color::Palette(n as u8),
                n if (NamedColor::DimBlack as usize..=NamedColor::DimWhite as usize)
                    .contains(&n) =>
                {
                    Color::Palette((n - NamedColor::DimBlack as usize) as u8)
                }
                _ => Color::Default,
            }
        }
    }
}

fn style(cell: &Cell) -> Style {
    let f = cell.flags;
    let mut flags = StyleFlags::empty();
    flags.set(StyleFlags::BOLD, f.contains(Flags::BOLD));
    flags.set(StyleFlags::FAINT, f.contains(Flags::DIM));
    flags.set(StyleFlags::ITALIC, f.contains(Flags::ITALIC));
    flags.set(StyleFlags::INVERSE, f.contains(Flags::INVERSE));
    flags.set(StyleFlags::INVISIBLE, f.contains(Flags::HIDDEN));
    flags.set(StyleFlags::STRIKETHROUGH, f.contains(Flags::STRIKEOUT));
    let underline = if f.contains(Flags::DOUBLE_UNDERLINE) {
        Underline::Double
    } else if f.contains(Flags::UNDERCURL) {
        Underline::Curly
    } else if f.contains(Flags::DOTTED_UNDERLINE) {
        Underline::Dotted
    } else if f.contains(Flags::DASHED_UNDERLINE) {
        Underline::Dashed
    } else if f.contains(Flags::UNDERLINE) {
        Underline::Single
    } else {
        Underline::None
    };
    Style {
        fg: color(cell.fg),
        bg: color(cell.bg),
        underline_color: cell.underline_color().map_or(Color::Default, color),
        underline,
        flags,
    }
}

impl TerminalEngine for AlacrittyEngine {
    fn feed(&mut self, bytes: &[u8]) {
        let core = self.core.get_mut();
        core.settle();
        core.parser.advance(&mut core.term, bytes);
        core.check_epoch();
        self.drain();
    }

    fn resize(&mut self, cols: u16, rows: u16, cell_px: (u16, u16)) {
        self.cell_px = cell_px;
        let core = self.core.get_mut();
        core.settle();
        core.term.resize(Size {
            cols: usize::from(cols.max(2)),
            rows: usize::from(rows.max(1)),
        });
        core.new_epoch();
        self.drain();
    }

    fn size(&self) -> (u16, u16) {
        let core = self.core.borrow();
        let grid = core.term.grid();
        (grid.columns() as u16, grid.screen_lines() as u16)
    }

    fn take_damage(&mut self) -> EngineDamage {
        let core = self.core.get_mut();
        core.settle();
        let damage = match core.term.damage() {
            alacritty_terminal::term::TermDamage::Full => EngineDamage::Full,
            alacritty_terminal::term::TermDamage::Partial(lines) => {
                EngineDamage::Rows(lines.map(|l| l.line as u16).collect())
            }
        };
        core.term.reset_damage();
        if std::mem::take(&mut self.full_damage) {
            return EngineDamage::Full;
        }
        damage
    }

    fn read_row(&self, y: isize, out: &mut RenderRow) -> bool {
        self.core.borrow_mut().settle();
        let core = self.core.borrow();
        let grid = core.term.grid();
        let top = -(grid.history_size() as isize);
        let bottom = grid.screen_lines() as isize - 1;
        if y < top || y > bottom {
            return false;
        }
        self.prune_links(&core.term);
        let id = self.next_row_id.get();
        self.next_row_id.set(id.wrapping_add(1));
        out.id = RowId(id);
        self.fill_row(&grid[Line(y as i32)], grid.columns(), out);
        true
    }

    fn history_len(&self) -> usize {
        self.core.borrow_mut().settle();
        self.core.borrow().term.grid().history_size()
    }

    fn row_id_at(&self, y: isize) -> Option<RowId> {
        self.core.borrow_mut().settle();
        let core = self.core.borrow();
        let grid = core.term.grid();
        let history = grid.history_size() as isize;
        if y < -history || y >= grid.screen_lines() as isize {
            return None;
        }
        let index = (history + y) as u64;
        if core.epoch >> EPOCH_BITS != 0 || index >> ROW_BITS != 0 {
            return None;
        }
        Some(RowId(core.epoch << ROW_BITS | index))
    }

    fn row_y(&self, id: RowId) -> Option<isize> {
        self.core.borrow_mut().settle();
        let core = self.core.borrow();
        if id.0 >> ROW_BITS != core.epoch {
            return None;
        }
        let grid = core.term.grid();
        let history = grid.history_size() as isize;
        let y = (id.0 & ((1 << ROW_BITS) - 1)) as isize - history;
        (y < grid.screen_lines() as isize).then_some(y)
    }

    fn hyperlink_uri(&self, id: u32) -> Option<String> {
        // A linear search by id: links are looked up on a hover or click, not per
        // frame, and the table is pruned (see the module docs).
        let links = self.links.borrow();
        links
            .ids
            .iter()
            .find(|(_, &link_id)| link_id == id)
            .map(|(link, _)| link.uri().to_owned())
    }

    fn prompt_starts(&self) -> Vec<isize> {
        Vec::new()
    }

    fn alt_screen(&self) -> bool {
        self.core.borrow_mut().settle();
        self.core
            .borrow()
            .term
            .mode()
            .contains(TermMode::ALT_SCREEN)
    }

    fn cursor(&self) -> EngineCursor {
        self.core.borrow_mut().settle();
        let core = self.core.borrow();
        let term = &core.term;
        let point = term.grid().cursor.point;
        let style = term.cursor_style();
        let (shape, shown) = match style.shape {
            AnsiCursorShape::Block | AnsiCursorShape::HollowBlock => (CursorShape::Block, true),
            AnsiCursorShape::Underline => (CursorShape::Underline, true),
            AnsiCursorShape::Beam => (CursorShape::Bar, true),
            AnsiCursorShape::Hidden => (CursorShape::Block, false),
        };
        EngineCursor {
            x: point.column.0 as u16,
            y: point.line.0.max(0) as u16,
            visible: shown && term.mode().contains(TermMode::SHOW_CURSOR),
            shape,
            blinking: style.blinking,
        }
    }

    fn take_pty_output(&mut self) -> Vec<u8> {
        self.drain();
        std::mem::take(&mut self.pty_out)
    }

    fn drain_events(&mut self, out: &mut Vec<EngineEvent>) {
        self.drain();
        out.append(&mut self.events);
    }

    fn synchronized(&self) -> bool {
        let mut core = self.core.borrow_mut();
        core.settle();
        core.held()
    }

    fn end_synchronized(&mut self) {
        let core = self.core.get_mut();
        if core.held() {
            // Apply what the program wrote during the hold, as alacritty's
            // own timeout does.
            core.parser.stop_sync(&mut core.term);
        }
        // No RenderHold(false), as the trait says; a later begin is a new
        // transition and raises RenderHold(true) again.
        self.seen_hold = false;
    }

    fn encode_key(&self, key: &KeyInput, out: &mut Vec<u8>) -> bool {
        self.core.borrow_mut().settle();
        let mode = *self.core.borrow().term.mode();
        let modes = LegacyKeyModes {
            cursor_key_application: mode.contains(TermMode::APP_CURSOR),
            keypad_key_application: mode.contains(TermMode::APP_KEYPAD),
            // alacritty does not track mode 1036: Alt always prefixes ESC.
            ..LegacyKeyModes::default()
        };
        encode_key_legacy(key, modes, out)
    }

    fn encode_paste(&self, text: &str, out: &mut Vec<u8>) {
        self.core.borrow_mut().settle();
        let bracketed = self
            .core
            .borrow()
            .term
            .mode()
            .contains(TermMode::BRACKETED_PASTE);
        encode_paste_with(text, bracketed, out);
    }

    fn encode_mouse(&self, ev: &MouseInput, out: &mut Vec<u8>) -> bool {
        let (tracking, format) = self.mouse_mode();
        encode_mouse_with(ev, tracking, format, self.cell_px, self.size(), out)
    }

    fn mouse_mode(&self) -> (MouseTracking, MouseFormat) {
        self.core.borrow_mut().settle();
        let mode = *self.core.borrow().term.mode();
        // alacritty keeps the three tracking modes exclusive.
        let tracking = if mode.contains(TermMode::MOUSE_MOTION) {
            MouseTracking::Any
        } else if mode.contains(TermMode::MOUSE_DRAG) {
            MouseTracking::Button
        } else if mode.contains(TermMode::MOUSE_REPORT_CLICK) {
            MouseTracking::Normal
        } else {
            MouseTracking::None
        };
        let format = if mode.contains(TermMode::SGR_MOUSE) {
            MouseFormat::Sgr
        } else if mode.contains(TermMode::UTF8_MOUSE) {
            MouseFormat::Utf8
        } else {
            MouseFormat::X10
        };
        (tracking, format)
    }

    fn alternate_scroll(&self) -> bool {
        self.core.borrow_mut().settle();
        let mode = *self.core.borrow().term.mode();
        mode.contains(TermMode::ALT_SCREEN) && mode.contains(TermMode::ALTERNATE_SCROLL)
    }

    fn set_theme_colors(&mut self, colors: &EngineColors) {
        // The theme is the fallback only: Term::colors() keeps what the
        // program set (OSC 4, 10, 11, 12) until it resets it.
        self.theme = colors.clone();
        self.drain();
    }

    fn colors(&self) -> EngineResolvedColors {
        self.core.borrow_mut().settle();
        let mut palette = [Rgb::new(0, 0, 0); 256];
        for (i, slot) in palette.iter_mut().enumerate() {
            *slot = self.color_at(i);
        }
        EngineResolvedColors {
            foreground: self.color_at(FG),
            background: self.color_at(BG),
            cursor: self.color_at(CURSOR),
            palette,
        }
    }

    fn set_visible(&mut self, _visible: bool) {}

    fn hibernate(&mut self) -> usize {
        0
    }

    /// An estimate: the cells of every row the grid holds (history and
    /// screen) plus the other screen, and the bytes a synchronized update
    /// holds. Cell extras (combining marks, links, underline colours) are
    /// not counted.
    fn memory_bytes(&self) -> usize {
        let core = self.core.borrow();
        let grid = core.term.grid();
        let row = std::mem::size_of::<Row<Cell>>() + grid.columns() * std::mem::size_of::<Cell>();
        (grid.total_lines() + grid.screen_lines()) * row + core.parser.sync_bytes_count()
    }

    fn capabilities(&self) -> EngineCaps {
        EngineCaps {
            row_ids: false,
            prompt_marks: false,
            cwd_osc7: false,
            compression: false,
            kitty_graphics: false,
        }
    }

    fn clear_buffer(&mut self) {
        let core = self.core.get_mut();
        core.settle();
        let grid = core.term.grid_mut();
        let y = grid.cursor.point.line.0.max(0) as usize;
        if y == 0 && grid.history_size() == 0 {
            return;
        }
        let lines = grid.screen_lines();
        // The cursor's row to the top: the rows above go into history
        // (none on the alternate screen), which is then dropped.
        grid.scroll_up(&(Line(0)..Line(lines as i32)), y);
        grid.clear_history();
        let blank = Cell::default();
        for line in 1..lines {
            grid[Line(line as i32)].reset(&blank);
        }
        grid.cursor.point.line = Line(0);
        // Every row moved or was erased: the old ids must not resolve to
        // the rows that took their place (decision 24).
        core.new_epoch();
        // alacritty keeps its damage tracking private: report the redraw
        // from the next take_damage.
        self.full_damage = true;
        self.drain();
    }

    fn set_cursor_default(&mut self, shape: CursorShape, blinking: bool) {
        self.cursor_default = ansi::CursorStyle {
            shape: match shape {
                CursorShape::Block => AnsiCursorShape::Block,
                CursorShape::Underline => AnsiCursorShape::Underline,
                CursorShape::Bar => AnsiCursorShape::Beam,
            },
            blinking,
        };
        self.apply_options();
    }

    fn set_scrollback_lines(&mut self, lines: usize) {
        self.scrollback_lines = lines;
        self.apply_options();
    }

    // alacritty_terminal ignores OSC 1337 inline images: nothing waits.
    fn image_hold(&self) -> Option<u64> {
        None
    }

    fn advance_for_image(&mut self, _id: u64, _rows: u16, _fallback: Option<&str>) {}

    fn expire_image_hold(&mut self, _now: Instant) -> Option<Instant> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A row id survives output that moves no rows, and stops resolving at
    /// the first scroll (decision 24).
    #[test]
    fn row_ids_last_until_rows_move() {
        let mut e = AlacrittyEngine::new(20, 3, 100);
        e.feed(b"one\r\ntwo");
        let _ = e.take_damage();
        let id = e.row_id_at(0).expect("row 0 has an id");
        e.feed(b"!");
        assert_eq!(e.row_y(id), Some(0), "typing on a row moves no rows");
        let _ = e.take_damage();
        e.feed(b"\r\nthree\r\nfour");
        assert_eq!(e.row_y(id), None, "a scroll ends the epoch");
        let id = e.row_id_at(-1).expect("history row has an id");
        assert_eq!(e.row_y(id), Some(-1));
        e.resize(30, 3, (8, 16));
        assert_eq!(e.row_y(id), None, "a resize ends the epoch");
    }

    /// An id of an old epoch never resolves again, past 2^32 epochs too,
    /// and the engine stops giving ids once every epoch is used.
    #[test]
    fn row_id_epochs_never_repeat() {
        let mut e = AlacrittyEngine::new(20, 3, 100);
        e.feed(b"one");
        let first = e.row_id_at(0).expect("row 0 has an id");
        // 2^32 epochs later: a 32-bit epoch would be back at `first`'s.
        let base = e.core.borrow().epoch;
        e.core.borrow_mut().epoch = base + u64::from(u32::MAX);
        e.core.borrow_mut().new_epoch();
        assert_eq!(e.row_y(first), None, "that epoch ended long ago");
        let id = e.row_id_at(0).expect("row 0 has an id");
        assert_ne!(id, first);
        assert_eq!(e.row_y(id), Some(0));
        // The last epoch an id can hold, then one more.
        e.core.borrow_mut().epoch = (1 << EPOCH_BITS) - 1;
        let last = e.row_id_at(0).expect("the last epoch still gives ids");
        assert_eq!(e.row_y(last), Some(0));
        e.core.borrow_mut().new_epoch();
        assert_eq!(e.row_y(last), None);
        assert_eq!(e.row_id_at(0), None, "no epoch left: no ids");
    }
}
