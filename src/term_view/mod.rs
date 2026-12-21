//! The terminal view: one pane's grid, drawn on the GPU.
//!
//! [`TerminalView`] owns a [`Pane`] and keeps a copy of the rows it last
//! drew. Each frame it locks the engine only to copy out what changed
//! (`take_damage`, then `read_row` for the damaged rows, the cursor and,
//! after a colour change, the colours), then shapes rows through its
//! [`RowCache`] and hands them to [`TerminalElement`], which paints
//! backgrounds, text and the cursor. Nothing gpui runs on the pane's reader
//! thread: its waker only pokes a channel, and a task on the UI thread
//! turns that into `cx.notify()`.
//!
//! The viewport can be scrolled back into history ([`TerminalView::scroll_lines`],
//! the mouse wheel). Screen row `r` then shows engine row `r - offset`
//! (negative rows are history). New output keeps a scrolled back viewport
//! on the same rows. On an engine with stable row ids (kimbo-vt) the view
//! finds the row it showed at the top again, so this holds also once the
//! scrollback is full and across a resize; when that row is evicted the
//! viewport goes to the oldest row. Without row ids the offset
//! grows with history only: once the scrollback is full the offset stays
//! and the rows under the viewport move up with the output, and a resize
//! keeps the offset. At offset 0 the view follows the bottom.
//!
//! The grid follows the element's size. A new window's pane is fitted on
//! its first frame. Later, each frame computes the columns and rows the
//! bounds hold, and once that size has not changed for [`RESIZE_DEBOUNCE`]
//! the pane (engine and PTY together) is resized, once per settled size.
//! A grid the program resized itself (DECCOLM) is fitted back the same way,
//! its debounce starting on the frame that first reads the new size.
//!
//! While a program holds synchronized output (mode 2026) the view reads
//! nothing and draws its last frame again, for at most
//! [`SYNC_HOLD_TIMEOUT`] from when it first saw the hold; a timer wakes it
//! then, so it draws even when no more output comes, and the view ends the
//! hold in the engine (`TerminalEngine::end_synchronized`). The program's
//! next begin is a new hold with its own timeout.
//!
//! The view is the only consumer of the pane's events
//! ([`Pane::take_events`]): it drains them when the pane wakes it, also
//! while hidden, and before each frame. Colour changes and synchronized
//! output holds it handles itself; titles, working directories, bells,
//! clipboard writes and notifications it re-emits as
//! [`TerminalEvent::Engine`] for its tab, with [`TerminalEvent::Output`]
//! after new output and [`TerminalEvent::Exited`] once the shell has ended
//! (having written [`PROCESS_EXITED`] under its output).
//!
//! A view in a hidden tab is not drawn ([`TerminalView::set_visible`]): it
//! keeps no shaped rows and no copy of the grid, and draws from scratch
//! when it is shown again.
//!
//! The mouse selects text (see `selecting`). The selection is held on row
//! ids, so it stays on its text as output scrolls it, and is drawn as an
//! overlay over the shaped rows (see `overlay`): the row cache never
//! changes for it, and a view with no selection does no work for it.
//!
//! A link under the pointer (see `link_hover`) is underlined in the same
//! overlay and opens on ⌘-click; it is looked up only when the pointer
//! moves into another cell.
//!
//! Find (see `finding`) keeps a query, its matches on row ids and the
//! current match; they are drawn in the same overlay, and new output
//! re-runs the search after `FIND_REFRESH`.
//!
//! Inline images (OSC 1337) are measured from their header when they
//! arrive, so the engine's hold is answered at once, and decoded on the
//! background executor. They are held on their anchor row's id (see
//! `images::paint`), drawn in the same overlay over their cells, hidden
//! on the alternate screen, and dropped (with their atlas texture) when
//! their row leaves the scrollback, past the pane's caps, or when the view
//! goes. An image Kimbo cannot draw prints its fallback line instead.

pub mod cell_glyphs;
pub mod element;
pub mod find_bar;
mod finding;
pub mod ime;
pub mod input;
pub mod link_hover;
pub mod menu;
pub mod overlay;
mod preview;
pub mod row_cache;
pub mod scrollbar;
pub mod selecting;
mod viewport;

use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::prelude::*;
use gpui::{
    div, point, px, size, App, AsyncApp, Bounds, EventEmitter, FocusHandle, Global, Hsla,
    KeyDownEvent, Pixels, Point, Rgba, ScrollDelta, ShapedLine, Size, Subscription, Task, TextRun,
    WeakEntity, Window,
};
use kimbo_config::look::TerminalFont;

use crate::engine::{
    CellWidth, CursorShape, EngineColors, EngineCursor, EngineDamage, EngineEvent,
    EngineResolvedColors, OptionAsAlt, RenderRow, RowId,
};
use crate::images::kitty::KittyImages;
use crate::images::paint::{PaneImages, PlacedImage};
use crate::images::{self, Refusal};
use crate::look::fonts::installed_families;
use crate::look::metrics::UNFOCUSED_PANE_OPACITY;
use crate::look::{Look, TokenKey};
use crate::pane::{Pane, PaneOptions, PaneState};
use crate::term_view::scrollbar::{self as bar, Fade, ScrollbarPaint};
use kimbo_core::text::prompts::pick_prompt;

pub use crate::look::cell_font::{CellMetrics, FALLBACK_FAMILY};
pub use element::TerminalElement;
pub use finding::{FindStatus, FindStep, FIND_REFRESH};
pub use link_hover::HoveredLink;
pub use overlay::OverlayPaint;
pub use row_cache::{RowCache, ShapedRow};

use row_cache::{cell_colors, rgb_to_rgba, shape_row, with_alpha, RowLook};
use viewport::Viewport;

/// The key context of a focused terminal, for key bindings (`cmd-v`).
pub const KEY_CONTEXT: &str = "Terminal";
/// Width of the bar cursor, in logical pixels.
pub const BAR_CURSOR_WIDTH: f32 = 2.0;
/// Height of the underline cursor, in logical pixels.
pub const UNDERLINE_CURSOR_HEIGHT: f32 = 2.0;
/// Border of the hollow block cursor (inactive window, in `fg-3`), in
/// logical pixels.
pub const HOLLOW_CURSOR_BORDER: f32 = 1.0;
/// How long the content size must stay the same before the pane is
/// resized to it (a window drag resizes the PTY once, at the end).
pub const RESIZE_DEBOUNCE: Duration = Duration::from_millis(50);
/// The longest the view keeps its last frame for a synchronized output
/// hold (Ghostty's `sync_reset_ms`).
pub const SYNC_HOLD_TIMEOUT: Duration = Duration::from_secs(1);
/// A blinking cursor is drawn this long, then hidden this long
/// (xterm.js's blink interval).
pub const CURSOR_BLINK_INTERVAL: Duration = Duration::from_millis(600);

/// A fallback line as the engine is fed it: plain text, then CR LF.
/// The cell size inline images are laid out in, in logical pixels.
fn image_cell(metrics: &CellMetrics) -> (f32, f32) {
    let cell = metrics.cell_size();
    (f32::from(cell.width), f32::from(cell.height))
}

fn fallback_bytes(line: &str) -> Vec<u8> {
    let mut out: Vec<u8> = line
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .into_bytes();
    out.extend_from_slice(b"\r\n");
    out
}

/// How a new window starts its terminal: the pane options (shell, size,
/// scrollback) and the font. Without this gpui global a window runs the
/// user's login shell with the default font. Tests install one that runs
/// `/bin/sh` with an empty `ENV` and a temporary `HOME`.
#[derive(Clone, Debug)]
pub struct TerminalLaunch {
    pub pane: PaneOptions,
    /// `None`: the font of the current [`Look`].
    pub font: Option<TerminalFont>,
    /// The grid follows the window's content area (the default). Off, the
    /// pane keeps `pane.cols` x `pane.rows`: for tests that draw a fixed
    /// grid.
    pub fit_to_window: bool,
}

impl Default for TerminalLaunch {
    fn default() -> Self {
        TerminalLaunch {
            pane: PaneOptions::default(),
            font: None,
            fit_to_window: true,
        }
    }
}

impl Global for TerminalLaunch {}

impl TerminalLaunch {
    /// `/bin/sh` with an empty `ENV` and `home` (created) as `HOME`, so the
    /// shell reads none of the user's config. For tests and benchmarks;
    /// the default font and size.
    pub fn isolated_sh(home: std::path::PathBuf) -> Self {
        if let Err(error) = std::fs::create_dir_all(&home) {
            log::warn!("could not create {}: {error}", home.display());
        }
        TerminalLaunch {
            pane: PaneOptions {
                shell: Some("/bin/sh".into()),
                env: vec![
                    ("ENV".into(), String::new()),
                    ("HOME".into(), home.display().to_string()),
                ],
                ..PaneOptions::default()
            },
            font: None,
            fit_to_window: true,
        }
    }
}

/// How every terminal draws and keeps its grid: the cursor, history,
/// ligatures, whether ANSI black is drawn as the transparent default
/// background, and whether prompt jumps work. One gpui global; each window pushes a change to every view
/// it holds ([`TerminalView::set_options`]), hidden tabs too.
#[derive(Clone, Debug, PartialEq)]
pub struct TerminalOptions {
    pub cursor_shape: CursorShape,
    pub cursor_blink: bool,
    pub scrollback_lines: usize,
    pub ligatures: bool,
    pub transparent_black: bool,
    /// Prompt jumps (⌘⇧↑, ⌘⇧↓) work: the Kimbo page's shell integration.
    pub shell_integration: bool,
}

impl TerminalOptions {
    /// The options `settings` give.
    pub fn from_settings(settings: &crate::settings::model::Settings) -> Self {
        TerminalOptions {
            cursor_shape: match settings.config.cursor.style.as_str() {
                "underline" => CursorShape::Underline,
                "bar" => CursorShape::Bar,
                _ => CursorShape::Block,
            },
            cursor_blink: settings.config.cursor.blink,
            scrollback_lines: settings.config.scrollback.lines,
            ligatures: settings.config.font.ligatures,
            transparent_black: settings.prefs.transparent_black_bg,
            shell_integration: settings.config.kimbo.shell_integration,
        }
    }
}

impl Default for TerminalOptions {
    fn default() -> Self {
        Self::from_settings(&crate::settings::model::Settings::defaults())
    }
}

impl Global for TerminalOptions {}

/// One row as last copied from the engine, with the row cache key its
/// shaped copy lives under: the row's id and a generation that changes only
/// when the cells change. A re-read row whose cells did not change keeps
/// its key, also when the engine gave it a new id, so it is not shaped
/// again.
#[derive(Clone, Debug)]
struct SnapRow {
    row: RenderRow,
    key: (RowId, u64),
}

impl Default for SnapRow {
    /// A row not read yet: no cells, a key no shaped row uses.
    fn default() -> Self {
        SnapRow {
            row: RenderRow::default(),
            key: (RowId(0), 0),
        }
    }
}

/// How the cursor is drawn this frame.
#[derive(Clone, Debug)]
pub(crate) enum CursorPaint {
    /// A filled block, with the glyph under it drawn again in the cell's
    /// background colour so it stays readable.
    Block {
        bounds: Bounds<Pixels>,
        color: Hsla,
        glyph: Option<Box<ShapedLine>>,
        /// A character drawn as a shape ([`cell_glyphs`]), in its colour on
        /// the cursor, in place of `glyph`.
        shape: Option<(char, Hsla)>,
    },
    /// The cell outline: a block cursor in an inactive window.
    Hollow { bounds: Bounds<Pixels>, color: Hsla },
    /// A filled rectangle: bar and underline cursors.
    Rect { bounds: Bounds<Pixels>, color: Hsla },
}

/// Everything [`TerminalElement`] paints in one frame (its prepaint state).
pub struct Frame {
    pub(crate) rows: Vec<Rc<ShapedRow>>,
    pub(crate) cell: Size<Pixels>,
    pub(crate) background: Hsla,
    pub(crate) cursor: Option<CursorPaint>,
    /// Text an input method is composing, drawn over the cursor.
    pub(crate) marked: Option<ime::MarkedPaint>,
    /// The selection, painted under the text and the cursor.
    pub(crate) overlay: OverlayPaint,
    /// The program tracks the mouse: the pointer is an arrow over the grid
    /// unless Shift is held.
    pub(crate) program_mouse: bool,
    /// A link is hovered: the pointer is a pointing hand over the grid.
    pub(crate) pointing: bool,
    /// The grid's hitbox, for the pointer style (set by the element).
    pub(crate) hitbox: Option<gpui::Hitbox>,
    /// The scrollbar, when it shows (set by the element).
    pub(crate) scrollbar: Option<ScrollbarPaint>,
    /// The scrollbar's input strip, for the pointer style.
    pub(crate) scrollbar_hitbox: Option<gpui::Hitbox>,
}

/// The auto-hiding scrollbar's state (see `term_view::scrollbar`).
#[derive(Default)]
struct ScrollbarState {
    /// A scroll asked for the thumb since the last frame.
    poked: bool,
    /// Shown, fading in, resting or fading out.
    fade: Option<Fade>,
    /// Draws when the fade out starts, and that time.
    timer: Option<(Instant, Task<()>)>,
    /// The pointer is over the thumb.
    hovered: bool,
    /// The thumb is dragged: the pointer's distance below its top.
    drag: Option<Pixels>,
    /// As drawn in the last frame.
    drawn: Option<ScrollbarPaint>,
}

/// What a view writes into its engine once its shell has exited.
pub const PROCESS_EXITED: &[u8] = b"\r\n[Process exited]\r\n";

/// What a view tells its tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TerminalEvent {
    /// The pane had new output (at most once per wake of the pane, so at
    /// most every `FRAME_INTERVAL` during a flood).
    Output,
    /// An engine event for the tab: `Title`, `Cwd`, `Bell`, `Clipboard`,
    /// `Notification` or `Command` (only with shell integration on). The view keeps colour changes and render holds.
    Engine(EngineEvent),
    /// The shell exited and all its output was fed (raised once).
    Exited(Option<i32>),
    /// The find results changed without a `find` call: the search ran
    /// again after output, or after the buffer was cleared.
    FindUpdated,
    /// A prompt jump (⌘⇧↑ or ⌘⇧↓) was asked while shell integration is
    /// off, so there are no prompt marks to jump to.
    PromptJumpUnavailable,
    /// A right click the terminal took (no mouse reporting, or Shift
    /// held), at this window position: the window opens the terminal's
    /// context menu there. The click has already selected the word under
    /// it, or kept the selection it landed in.
    ContextMenu(Point<Pixels>),
    /// A key the program gets, or a committed composition: the window's
    /// mascot wakes and counts it.
    Typed,
}

/// A pane's grid as a gpui view.
pub struct TerminalView {
    pane: Pane,
    font: TerminalFont,
    metrics: CellMetrics,
    colors: EngineResolvedColors,
    /// The theme colours last given to the engine, so a look change that
    /// leaves them alone (opacity only) does not re-send them (kimbo-vt
    /// reports the colour scheme to the program on each).
    theme_colors: EngineColors,
    /// A `ColorsChanged` arrived and the colours were not read yet (a
    /// synchronized output hold defers the read).
    colors_dirty: bool,
    opacity: f32,
    /// The block cursor's outline while the window is not active or the
    /// view is not focused: `fg-3`.
    outline: Hsla,
    /// An unfocused pane: every colour but the default ground is drawn at
    /// [`UNFOCUSED_PANE_OPACITY`] (see [`TerminalView::set_dimmed`]).
    dimmed: bool,
    rows: Vec<SnapRow>,
    cursor: EngineCursor,
    next_generation: u64,
    cache: RowCache,
    events: Vec<crate::engine::EngineEvent>,
    grid_origin: Option<Point<Pixels>>,
    frames: u64,
    /// The engine's grid size as last read.
    grid: (u16, u16),
    /// Rows the viewport is scrolled back into history (0: at the bottom).
    offset: usize,
    /// The offset of the rows in `rows` (kept while hidden: the offset
    /// `hidden_anchor` was drawn at).
    drawn_offset: usize,
    /// The id of the top row drawn before the view was hidden, when it was
    /// scrolled back on an engine with row ids: a hidden view keeps no
    /// rows, and this lets it find the same rows when it is shown again.
    hidden_anchor: Option<RowId>,
    /// History length at the last read, to keep a scrolled back viewport
    /// on its rows as history grows.
    last_history: usize,
    /// Wheel movement not yet a whole row, in rows.
    scroll_accum: f32,
    /// The size of the grid area (the element less its padding) in the
    /// last frame.
    grid_area: Option<Size<Pixels>>,
    /// The grid size the content bounds hold, last computed.
    resize_target: Option<(u16, u16)>,
    /// Resizes the pane to `resize_target` once it has settled.
    resize_task: Option<Task<()>>,
    /// `resize_task` has not run yet.
    resize_pending: bool,
    /// The pane was fitted to the content area at least once.
    fitted_once: bool,
    /// The grid follows the content area (off: the pane keeps its size).
    fit_to_window: bool,
    /// A resize happened since the last read.
    resized: bool,
    /// When the view first saw the synchronized output hold in progress
    /// (test clock in tests).
    hold_started: Option<Instant>,
    /// Wakes the view when the hold times out, and that deadline.
    hold_timer: Option<(Instant, Task<()>)>,
    /// Keys go to the pane while this has focus.
    focus_handle: FocusHandle,
    /// Option as Meta for this pane's keys.
    option_as_alt: OptionAsAlt,
    mouse: input::MouseState,
    /// The selection (see `selecting`), held on row ids.
    selection: Option<kimbo_core::text::select::Selection>,
    select_state: selecting::SelectState,
    /// The screen rows the selection was drawn on in the last frame.
    overlay_rows: Vec<u16>,
    /// The `selection` token.
    selection_color: Hsla,
    /// The find (see `finding`): `None` without a query.
    find: Option<finding::FindState>,
    /// The screen rows a find match was drawn on in the last frame.
    overlay_match_rows: Vec<u16>,
    /// The `match`, `match-current` and `on-match-current` tokens.
    match_color: Hsla,
    match_current_color: Hsla,
    on_match_current: crate::engine::Rgb,
    /// The hovered link, its lookups and a ⌘ press on it (see
    /// `link_hover`).
    links: link_hover::LinkState,
    /// The image hover preview (see `preview`).
    preview: preview::PreviewState,
    /// Inline images (OSC 1337) on their rows.
    images: PaneImages,
    /// Kitty graphics: the engine's placements and their decoded pixels.
    kitty: KittyImages,
    /// Where inline images were drawn in the last frame.
    drawn_images: Vec<Bounds<Pixels>>,
    /// The scrollbar.
    scrollbar: ScrollbarState,
    /// The `fg` token, the thumb's colour.
    thumb_color: Hsla,
    /// The alternate screen was shown at the last read (no scrollbar).
    alt_screen: bool,
    /// Text an input method is composing (see `ime`).
    marked: Option<ime::Marked>,
    /// Drawn in a window (the tab in front). A hidden view keeps no
    /// shaped rows and no copy of the grid.
    visible: bool,
    /// [`TerminalEvent::Exited`] was raised.
    exit_reported: bool,
    /// Paste actions this view handled (⌘V, Edit > Paste), whatever the
    /// clipboard held. Tests read it to check the key route without
    /// writing the user's clipboard.
    paste_dispatches: usize,
    /// The [`TerminalOptions`] in effect for this view.
    options: TerminalOptions,
    /// The last frame drew the cursor, and as the hollow outline.
    cursor_drawn: (bool, bool),
    /// When the blinking cursor's visible phase last began: input sent
    /// and output fed restart it (test clock in tests).
    blink_epoch: Instant,
    /// Draws the next blink phase, and when. Only while a blinking cursor
    /// is drawn (focused view, active window); none otherwise.
    blink_timer: Option<(Instant, Task<()>)>,
    _redraw: Task<()>,
    /// Drops marked text when the view loses focus (see `ime`).
    _focus_out: Subscription,
    /// Dismisses the image preview when the window goes inactive.
    _activation: Subscription,
    /// Drops a thumbnail still shown and the inline images from the atlas
    /// when the view goes.
    _release: Subscription,
}

impl EventEmitter<TerminalEvent> for TerminalView {}

impl TerminalView {
    /// The grid as drawn: its rows, scrolled to `drawn_offset`.
    fn drawn_viewport(&self) -> Viewport {
        Viewport::new(self.grid.1, self.drawn_offset)
    }

    /// The rows of the last snapshot, scrolled to `drawn_offset`.
    fn snapshot_viewport(&self) -> Viewport {
        let rows = u16::try_from(self.rows.len()).unwrap_or(u16::MAX);
        Viewport::new(rows, self.drawn_offset)
    }

    /// A view of `pane`, coloured by `look` and drawn in `font`. The pane's
    /// engine gets the look's terminal colours here; the caller sizes the
    /// pane (its cell size comes from [`CellMetrics::measure`] with the
    /// same font).
    pub fn new(
        pane: Pane,
        look: &Look,
        font: &TerminalFont,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let fit_to_window = cx
            .try_global::<TerminalLaunch>()
            .is_none_or(|launch| launch.fit_to_window);
        let theme_colors = EngineColors::from_tokens(look.tokens(), look.base());
        let options = cx
            .try_global::<TerminalOptions>()
            .cloned()
            .unwrap_or_default();
        let (colors, grid, history) = {
            let mut engine = pane.engine();
            engine.set_theme_colors(&theme_colors);
            // The pane was spawned with the launch's history limit (which
            // the settings keep equal to `options.scrollback_lines`); the
            // cursor default comes from the options.
            engine.set_cursor_default(options.cursor_shape, options.cursor_blink);
            (engine.colors(), engine.size(), engine.history_len())
        };
        let metrics = CellMetrics::measure(
            window.text_system(),
            &installed_families(cx),
            font,
            window.scale_factor(),
        );
        pane.engine().set_image_cell(image_cell(&metrics));

        // The reader thread calls the waker at most every 8 ms; it only
        // pokes this channel (a full channel already means "woken"), and
        // the task below hands the wake to the view on the UI thread, which
        // takes the pane's events and redraws if it is visible.
        let (tx, rx) = async_channel::bounded::<()>(1);
        let waker_tx = tx.clone();
        pane.set_waker(Box::new(move || {
            waker_tx.try_send(()).ok();
        }));
        // A shell that ended before the waker was set woke nobody: wake
        // the view once so it reports the exit (and its tab closes). A
        // shell that ends from here on wakes it through the waker.
        if pane.state() != PaneState::Running {
            tx.try_send(()).ok();
        }
        let focus_handle = cx.focus_handle();
        // gpui ends a composition only on a mouse press: a view that loses
        // focus (another tab, another pane) drops its marked text, or keys
        // would keep going to a composition the user cannot see.
        let focus_out = cx.on_focus_out(&focus_handle, window, |view, _, _, cx| {
            view.discard_marked_text(cx)
        });
        let activation = cx.observe_window_activation(window, |view, window, cx| {
            if !window.is_window_active() {
                view.preview_dismiss(cx);
            }
        });
        let release = cx.on_release(|view, cx| {
            view.preview_take_down(cx);
            for image in view.images.clear().into_iter().chain(view.kitty.clear()) {
                cx.drop_image(image, None);
            }
        });
        let redraw = cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            while rx.recv().await.is_ok() {
                if this.update(cx, |view, cx| view.pane_woke(cx)).is_err() {
                    break;
                }
            }
        });

        TerminalView {
            pane,
            font: font.clone(),
            metrics,
            colors,
            theme_colors,
            colors_dirty: false,
            opacity: look.opacity.clamp(0.0, 1.0),
            outline: look.color(TokenKey::Fg3),
            selection_color: look.color(TokenKey::Selection),
            find: None,
            overlay_match_rows: Vec::new(),
            match_color: look.color(TokenKey::Match),
            match_current_color: look.color(TokenKey::MatchCurrent),
            on_match_current: on_match_current(look),
            dimmed: false,
            rows: Vec::new(),
            cursor: EngineCursor::default(),
            next_generation: 0,
            cache: RowCache::new(),
            events: Vec::new(),
            grid_origin: None,
            frames: 0,
            grid,
            offset: 0,
            drawn_offset: 0,
            hidden_anchor: None,
            last_history: history,
            scroll_accum: 0.0,
            grid_area: None,
            resize_target: None,
            resize_task: None,
            resize_pending: false,
            fitted_once: false,
            fit_to_window,
            resized: false,
            hold_started: None,
            hold_timer: None,
            focus_handle,
            option_as_alt: input::DEFAULT_OPTION_AS_ALT,
            mouse: input::MouseState::default(),
            selection: None,
            select_state: selecting::SelectState::default(),
            overlay_rows: Vec::new(),
            links: link_hover::LinkState::default(),
            preview: preview::PreviewState::default(),
            images: PaneImages::default(),
            kitty: KittyImages::default(),
            drawn_images: Vec::new(),
            scrollbar: ScrollbarState::default(),
            thumb_color: look.color(TokenKey::Fg),
            alt_screen: false,
            marked: None,
            visible: true,
            exit_reported: false,
            paste_dispatches: 0,
            options,
            cursor_drawn: (false, false),
            blink_epoch: cx.background_executor().now(),
            blink_timer: None,
            _redraw: redraw,
            _focus_out: focus_out,
            _activation: activation,
            _release: release,
        }
    }

    /// The inline images this pane keeps (anchor row, column, cells),
    /// oldest first; an image whose row left the buffer is not listed.
    pub fn images(&self) -> Vec<(RowId, u16, (u16, u16))> {
        if self.images.is_empty() {
            return Vec::new();
        }
        let engine = self.pane.engine();
        let alt = engine.alt_screen();
        let mut list = self.images.list();
        // The other screen's rows do not resolve; they are not gone.
        list.retain(|(id, _, _)| alt || engine.row_y(*id).is_some());
        list
    }

    /// Where inline images were drawn in the last frame.
    pub fn drawn_images(&self) -> Vec<Bounds<Pixels>> {
        self.drawn_images.clone()
    }

    /// Decoded image bytes the pane keeps (and reserves for decodes in
    /// flight).
    pub fn image_bytes(&self) -> usize {
        self.images.bytes() + self.kitty.bytes()
    }

    /// The scrollbar as drawn in the last frame; `None` when it was not.
    pub fn drawn_scrollbar(&self) -> Option<ScrollbarPaint> {
        self.scrollbar.drawn
    }

    pub fn pane(&self) -> &Pane {
        &self.pane
    }

    /// Focus this to send keys to the pane.
    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus_handle
    }

    pub fn cell_size(&self) -> Size<Pixels> {
        self.metrics.cell_size()
    }

    pub fn metrics(&self) -> &CellMetrics {
        &self.metrics
    }

    pub fn font(&self) -> &TerminalFont {
        &self.font
    }

    pub fn row_cache(&self) -> &RowCache {
        &self.cache
    }

    /// Scrolls the viewport `delta` rows: positive back into history,
    /// negative towards the bottom, clamped to the history the engine
    /// holds. The caller redraws (`cx.notify()`).
    pub fn scroll_lines(&mut self, delta: isize) {
        let history = self.pane.engine().history_len();
        let offset = isize::try_from(self.offset).unwrap_or(isize::MAX);
        let target = offset
            .saturating_add(delta)
            .clamp(0, isize::try_from(history).unwrap_or(isize::MAX));
        let before = self.offset;
        self.offset = usize::try_from(target).unwrap_or(0);
        if delta != 0 {
            // A scroll shows the scrollbar (next frame).
            self.scrollbar.poked = true;
        }
        if self.offset != before {
            // The rows move under the pointer: no link until it moves.
            self.clear_link_hover();
        }
        if self.offset == 0 || self.offset == history {
            // At an end, leftover wheel movement must not carry over.
            self.scroll_accum = 0.0;
        }
    }

    /// Rows the viewport is scrolled back into history; 0 at the bottom.
    pub fn viewport_offset(&self) -> usize {
        self.offset
    }

    /// Turns the prompt jumps on or off for this view alone (a test seam;
    /// the settings set it for every view through [`Self::set_options`]).
    pub fn set_shell_integration(&mut self, on: bool) {
        self.options.shell_integration = on;
    }

    /// ⌘⇧↑ and ⌘⇧↓: scrolls so the prompt [`pick_prompt`] names is the top
    /// row, clamped to the history. Without shell integration it only
    /// raises [`TerminalEvent::PromptJumpUnavailable`].
    pub fn jump_prompt(&mut self, forward: bool, cx: &mut Context<Self>) {
        if !self.options.shell_integration {
            cx.emit(TerminalEvent::PromptJumpUnavailable);
            return;
        }
        let rows = self.pane.engine().prompt_starts();
        let top = -isize::try_from(self.offset).unwrap_or(isize::MAX);
        let Some(target) = pick_prompt(&rows, top, forward) else {
            return;
        };
        self.scroll_lines(top.saturating_sub(target));
        cx.notify();
    }

    /// Back to the bottom, following new output again. The caller redraws.
    pub fn scroll_to_bottom(&mut self) {
        if self.offset != 0 {
            self.clear_link_hover();
        }
        self.offset = 0;
        self.scroll_accum = 0.0;
    }

    /// Clear buffer (⌘L), as xterm.js's `term.clear()`: the engine keeps the
    /// cursor's row on top and drops the rest of the screen and the
    /// history (see `TerminalEngine::clear_buffer`); the view follows
    /// the bottom again and shapes every row anew. The selection ends
    /// and an open find runs again over what is left. The program is told
    /// nothing.
    pub fn clear_buffer(&mut self, cx: &mut Context<Self>) {
        self.pane.engine().clear_buffer();
        self.clear_selection(cx);
        self.scroll_to_bottom();
        self.clear_row_cache();
        self.find_after_clear(cx);
        cx.notify();
    }

    /// Sends the user's input (keys, pastes) to the program. Typing
    /// scrolls to the bottom and clears the selection. Returns `false` when the pane refused it
    /// (its pending input is full; the pane logs that).
    pub fn send_input(&mut self, bytes: &[u8], cx: &mut Context<Self>) -> bool {
        if bytes.is_empty() {
            return true;
        }
        if self.offset != 0 {
            self.scroll_to_bottom();
            cx.notify();
        }
        // Typing shows a blinking cursor at once and starts its phase over.
        self.blink_epoch = cx.background_executor().now();
        if self.cursor.blinking {
            cx.notify();
        }
        // Typing or pasting ends the selection, as in xterm.
        self.clear_selection(cx);
        self.pane.write(bytes)
    }

    /// One wheel or trackpad movement through history. Returns whether
    /// the viewport moved. Positive `y` scrolls back; a pixel delta counts
    /// in rows of the cell height, with the remainder kept for the next
    /// event.
    pub fn scroll_wheel(&mut self, delta: ScrollDelta) -> bool {
        let whole = self.wheel_rows(delta);
        if whole == 0 {
            return false;
        }
        let before = self.offset;
        self.scroll_lines(whole);
        self.offset != before
    }

    /// Whole rows of wheel movement, positive back into history, keeping
    /// the remainder for the next event.
    fn wheel_rows(&mut self, delta: ScrollDelta) -> isize {
        let rows = match delta {
            ScrollDelta::Lines(lines) => lines.y,
            ScrollDelta::Pixels(pixels) => {
                let cell = f32::from(self.cell_size().height);
                if cell > 0.0 {
                    f32::from(pixels.y) / cell
                } else {
                    0.0
                }
            }
        };
        if !rows.is_finite() {
            return 0;
        }
        self.scroll_accum += rows;
        let whole = self.scroll_accum.trunc();
        self.scroll_accum -= whole;
        // `as` saturates for floats beyond isize.
        whole as isize
    }

    /// The rows drawn in the last frame, as text: wide characters once,
    /// blank cells as spaces, trailing blanks trimmed. What the user sees,
    /// for tests.
    pub fn visible_text(&self) -> Vec<String> {
        self.rows
            .iter()
            .map(|snap| {
                let mut s = String::new();
                for cell in &snap.row.cells {
                    match (&cell.width, &cell.text) {
                        (CellWidth::Spacer, _) => {}
                        (_, crate::engine::CellText::Empty) => s.push(' '),
                        (_, crate::engine::CellText::Char(c)) => s.push(*c),
                        (_, crate::engine::CellText::Cluster(g)) => s.push_str(g),
                    }
                }
                s.trim_end().to_owned()
            })
            .collect()
    }

    /// Draws the view as an unfocused pane (`dimmed`) or at full colour.
    /// While dimmed, glyphs, non-default cell backgrounds, the cursor and
    /// marked text have their alpha multiplied by
    /// [`UNFOCUSED_PANE_OPACITY`]; the default ground stays `bg` at the
    /// window opacity, so every pane shares one ground. Shaped rows carry
    /// their colours, so a change drops them once.
    pub fn set_dimmed(&mut self, dimmed: bool, cx: &mut Context<Self>) {
        if self.dimmed == dimmed {
            return;
        }
        self.dimmed = dimmed;
        self.cache.clear();
        cx.notify();
    }

    /// Drawn as an unfocused pane (see [`TerminalView::set_dimmed`]).
    pub fn is_dimmed(&self) -> bool {
        self.dimmed
    }

    /// The factor every colour but the default ground is drawn at.
    pub(crate) fn paint_alpha(&self) -> f32 {
        if self.dimmed {
            UNFOCUSED_PANE_OPACITY
        } else {
            1.0
        }
    }

    /// Drops every shaped row; the next frame shapes the screen again.
    pub fn clear_row_cache(&mut self) {
        self.cache.clear();
    }

    /// The default background the view paints, with the window opacity.
    pub fn background(&self) -> Rgba {
        let mut background = rgb_to_rgba(self.colors.background);
        background.a = self.opacity;
        background
    }

    /// The colours cells were last resolved with.
    pub fn colors(&self) -> &EngineResolvedColors {
        &self.colors
    }

    /// The size of the area the grid was laid out in in the last frame
    /// (`None` before the first).
    pub fn grid_area(&self) -> Option<Size<Pixels>> {
        self.grid_area
    }

    /// The grid follows the view's bounds (off: the pane keeps the launch
    /// size, see [`TerminalLaunch::fit_to_window`]).
    pub fn fits_bounds(&self) -> bool {
        self.fit_to_window
    }

    pub fn frames_drawn(&self) -> u64 {
        self.frames
    }

    /// Where cell (`col`, `row`) was drawn in the last frame, in window
    /// coordinates. `None` before the first frame.
    pub fn cell_bounds(&self, col: u16, row: u16) -> Option<Bounds<Pixels>> {
        let origin = self.grid_origin?;
        let cell = self.cell_size();
        Some(Bounds::new(
            point(
                origin.x + cell.width * f32::from(col),
                origin.y + cell.height * f32::from(row),
            ),
            cell,
        ))
    }

    /// Recolours the grid from `look`'s tokens and takes its opacity for
    /// the default background. Colours a program set stay (see
    /// `TerminalEngine::set_theme_colors`); the engine raises no
    /// `ColorsChanged` for a theme change on every engine, so the colours
    /// are read back here.
    pub fn set_look(&mut self, look: &Look, cx: &mut Context<Self>) {
        let theme_colors = EngineColors::from_tokens(look.tokens(), look.base());
        if theme_colors != self.theme_colors {
            let colors = {
                let mut engine = self.pane.engine();
                engine.set_theme_colors(&theme_colors);
                engine.colors()
            };
            self.theme_colors = theme_colors;
            self.colors = colors;
            self.cache.clear();
        }
        self.opacity = look.opacity.clamp(0.0, 1.0);
        self.outline = look.color(TokenKey::Fg3);
        self.selection_color = look.color(TokenKey::Selection);
        self.match_color = look.color(TokenKey::Match);
        self.match_current_color = look.color(TokenKey::MatchCurrent);
        self.on_match_current = on_match_current(look);
        self.thumb_color = look.color(TokenKey::Fg);
        cx.notify();
    }

    /// Draws in `font` from the next frame on. The pane keeps its grid size
    /// and learns the new cell size.
    pub fn set_font(&mut self, font: &TerminalFont, window: &mut Window, cx: &mut Context<Self>) {
        self.font = font.clone();
        self.remeasure(window, cx);
        cx.notify();
    }

    fn remeasure(&mut self, window: &mut Window, cx: &App) {
        let metrics = CellMetrics::measure(
            window.text_system(),
            &installed_families(cx),
            &self.font,
            window.scale_factor(),
        );
        self.pane.engine().set_image_cell(image_cell(&metrics));
        if metrics.cell_px() != self.metrics.cell_px() {
            let (cols, rows) = self.pane.engine().size();
            self.pane.resize(cols, rows, metrics.cell_px());
        }
        self.metrics = metrics;
        self.cache.clear();
    }

    /// Takes `options` (cursor, history, ligatures, transparent black,
    /// prompt jumps).
    /// The engine gets a new cursor default or history limit, under one
    /// lock, only when they changed; a ligatures or transparent black
    /// change drops the shaped rows.
    pub fn set_options(&mut self, options: &TerminalOptions, cx: &mut Context<Self>) {
        if &self.options == options {
            return;
        }
        let old = &self.options;
        let cursor = (options.cursor_shape, options.cursor_blink);
        let cursor_changed = (old.cursor_shape, old.cursor_blink) != cursor;
        let lines_changed = old.scrollback_lines != options.scrollback_lines;
        if cursor_changed || lines_changed {
            let mut engine = self.pane.engine();
            if cursor_changed {
                engine.set_cursor_default(cursor.0, cursor.1);
            }
            if lines_changed {
                engine.set_scrollback_lines(options.scrollback_lines);
            }
        }
        // Rows are shaped with these two: shape them again.
        if (old.ligatures, old.transparent_black) != (options.ligatures, options.transparent_black)
        {
            self.cache.clear();
        }
        self.options = options.clone();
        cx.notify();
    }

    /// The last frame drew the cursor (a blinking cursor in its hidden
    /// phase is not drawn).
    pub fn cursor_visible(&self) -> bool {
        self.cursor_drawn.0
    }

    /// The last frame drew the cursor as the hollow outline (an unfocused
    /// view or an inactive window).
    pub fn cursor_hollow(&self) -> bool {
        self.cursor_drawn.1
    }

    pub fn options(&self) -> &TerminalOptions {
        &self.options
    }

    /// The view is drawn (its tab is in front).
    pub fn is_visible(&self) -> bool {
        self.visible
    }

    /// Shows or hides the view (its tab comes to the front or goes behind
    /// another). Hiding tells the engine, drops every shaped row and the
    /// copy of the grid; the shell keeps running and its output is still
    /// fed. Showing tells the engine and draws the next frame from
    /// scratch, fitted at once to the content area (the window may have
    /// been resized meanwhile).
    pub fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if visible == self.visible {
            return;
        }
        self.visible = visible;
        self.pane.engine().set_visible(visible);
        if visible {
            self.fitted_once = false;
            cx.notify();
        } else {
            // The anchor outlives the rows; `drawn_offset` stays with it.
            self.hidden_anchor = self
                .rows
                .first()
                .filter(|_| self.drawn_offset > 0)
                .map(|snap| snap.row.id);
            self.cache.clear();
            self.rows = Vec::new();
            self.resize_task = None;
            self.resize_pending = false;
            self.hold_timer = None;
            self.blink_timer = None;
            self.scrollbar = ScrollbarState::default();
            self.clear_link_hover();
            self.preview_reset(cx);
            self.discard_marked_text(cx);
        }
    }

    /// The pane woke the view: new output, or its shell ended.
    fn pane_woke(&mut self, cx: &mut Context<Self>) {
        // Output starts a blinking cursor's visible phase over.
        self.blink_epoch = cx.background_executor().now();
        self.drain_events(cx);
        cx.emit(TerminalEvent::Output);
        self.schedule_find_refresh(cx);
        if !self.exit_reported {
            if let PaneState::Exited(code) = self.pane.state() {
                self.exit_reported = true;
                // The pane stays, with this line under the shell's last
                // output. All of that output
                // was fed before the state became `Exited`.
                self.pane.engine().feed(PROCESS_EXITED);
                cx.emit(TerminalEvent::Exited(code));
            }
        }
        if self.visible {
            cx.notify();
        }
    }

    /// Takes the pane's events: the view's own are handled here, the tab's
    /// are emitted. The only place that drains the pane's events.
    fn drain_events(&mut self, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        let mut events = std::mem::take(&mut self.events);
        self.pane.take_events(&mut events);
        // Events of output an image held back, handled in a second round.
        let mut released = Vec::new();
        loop {
            for event in events.drain(..) {
                match event {
                    EngineEvent::ColorsChanged => self.colors_dirty = true,
                    EngineEvent::RenderHold(true) => {
                        self.hold_started.get_or_insert(now);
                    }
                    EngineEvent::RenderHold(false) => self.hold_started = None,
                    EngineEvent::InlineImage(img, fit) => {
                        self.inline_image(img, fit, &mut released, cx)
                    }
                    EngineEvent::ImagesCleared(tokens) => {
                        // Clearing the screen removes the
                        // images on it, as iTerm2 does.
                        for token in tokens {
                            if let Some(Some(image)) = self.images.take(token) {
                                cx.drop_image(image, None);
                            }
                        }
                        cx.notify();
                    }
                    // Command marks count only with shell integration on.
                    EngineEvent::Command(_) if !self.options.shell_integration => {}
                    event @ (EngineEvent::Title(_)
                    | EngineEvent::Command(_)
                    | EngineEvent::Cwd(_)
                    | EngineEvent::Bell
                    | EngineEvent::Clipboard { .. }
                    | EngineEvent::Notification { .. }) => cx.emit(TerminalEvent::Engine(event)),
                }
            }
            if released.is_empty() {
                break;
            }
            std::mem::swap(&mut events, &mut released);
        }
        // Kept for its capacity.
        self.events = events;
    }

    /// Copies what changed out of the engine. The engine lock is held only
    /// here, never while shaping or painting.
    fn sync(&mut self, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        self.drain_events(cx);

        let mut engine = self.pane.engine();
        // The engine's state, not the events, is the truth: a hold can end
        // without an event (DECCOLM).
        if engine.synchronized() {
            let started = *self.hold_started.get_or_insert(now);
            let deadline = started + SYNC_HOLD_TIMEOUT;
            if now < deadline {
                // Mid-hold: draw the last frame again, read nothing. The
                // timer draws at the deadline even if no output comes.
                drop(engine);
                if self.hold_timer.as_ref().map(|(at, _)| *at) != Some(deadline) {
                    let wait = deadline - now;
                    let timer = cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                        cx.background_executor().timer(wait).await;
                        this.update(cx, |_, cx| cx.notify()).ok();
                    });
                    self.hold_timer = Some((deadline, timer));
                }
                return;
            }
            // The hold ran out: end it in the engine (what the program wrote
            // during it is on the grid then) and draw. The program's next
            // begin is a new hold.
            engine.end_synchronized();
        }
        self.hold_started = None;
        self.hold_timer = None;

        let history = engine.history_len();
        let before = (self.offset, self.last_history);
        let resized = std::mem::take(&mut self.resized);
        if self.offset > 0 {
            self.offset = self.follow_rows(&**engine, history, resized);
        }
        self.hidden_anchor = None;
        self.offset = self.offset.min(history);
        self.last_history = history;
        let offset = self.offset;
        // Output that moves a scrolled back viewport (the thumb moves)
        // shows the scrollbar; output at the bottom does not.
        if offset > 0 && (offset, history) != before {
            self.scrollbar.poked = true;
        }
        self.alt_screen = engine.alt_screen();

        let colors = self.colors_dirty.then(|| engine.colors());
        let damage = engine.take_damage();
        let (cols, rows) = engine.size();
        self.grid = (cols, rows);
        let cursor = engine.cursor();
        let mouse_mode = engine.mouse_mode().0;
        // Damage names screen rows. A scrolled viewport shows other rows,
        // so it reads every visible row; unchanged ones keep their shaped
        // copy (see below).
        let full = matches!(damage, EngineDamage::Full)
            || usize::from(rows) != self.rows.len()
            || offset != 0
            || offset != self.drawn_offset;
        let wanted: Vec<u16> = match damage {
            _ if full => (0..rows).collect(),
            EngineDamage::Rows(ys) => ys.into_iter().filter(|y| *y < rows).collect(),
            EngineDamage::Full => unreachable!("full damage is handled above"),
        };
        let shift = isize::try_from(offset).unwrap_or(isize::MAX);
        let mut fresh = Vec::with_capacity(wanted.len());
        for y in wanted {
            let mut row = RenderRow::default();
            if engine.read_row(y as isize - shift, &mut row) {
                fresh.push((y, row));
            }
        }
        // Images whose row left the scrollback go (the other screen's rows
        // do not resolve while it is shown; they are not gone).
        let mut dropped = if self.images.is_empty() || engine.alt_screen() {
            Vec::new()
        } else {
            self.images.retain(|id| engine.row_y(id).is_some())
        };
        // Kitty graphics: a new snapshot when they changed (or the screens
        // switched); its images are decoded off this thread.
        let kitty =
            (engine.kitty_generation() != self.kitty.generation()).then(|| engine.kitty_graphics());
        drop(engine);
        if let Some(graphics) = kitty {
            dropped.extend(self.kitty.update(graphics));
            self.kitty_decode(cx);
        }
        for image in dropped {
            cx.drop_image(image, None);
        }
        self.drawn_offset = offset;
        self.follow_tracking(mouse_mode);

        if let Some(colors) = colors {
            self.colors_dirty = false;
            if colors != self.colors {
                self.colors = colors;
                self.cache.clear();
            }
        }
        self.cursor = cursor;

        // A row keeps its cache key when its cells did not change: found
        // by id when it moved (scrolling), else at the same position (an
        // engine without stable row ids, or a damaged row that did not
        // change). Its shaped copy is then reused.
        let old: HashMap<RowId, usize> = self
            .rows
            .iter()
            .enumerate()
            .map(|(i, snap)| (snap.row.id, i))
            .collect();
        let mut updates = Vec::with_capacity(fresh.len());
        for (y, row) in fresh {
            let same = |snap: &&SnapRow| snap.row.cells == row.cells;
            let by_id = old.get(&row.id).map(|&i| &self.rows[i]).filter(same);
            let in_place = self.rows.get(usize::from(y)).filter(same);
            let key = match by_id.or(in_place) {
                Some(snap) => snap.key,
                None => {
                    self.next_generation += 1;
                    (row.id, self.next_generation)
                }
            };
            updates.push((y, SnapRow { row, key }));
        }
        if full {
            self.rows = vec![SnapRow::default(); usize::from(rows)];
        }
        for (y, snap) in updates {
            self.rows[usize::from(y)] = snap;
        }
    }

    /// Prepares one frame for the grid at `bounds`.
    pub(crate) fn prepare_frame(
        &mut self,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Frame {
        self.frames += 1;
        self.grid_origin = Some(bounds.origin);
        self.grid_area = Some(bounds.size);
        if window.scale_factor() != self.metrics.scale {
            self.remeasure(window, cx);
        }
        // Sized first, so a new window's first frame reads the fitted grid.
        self.track_size(bounds.size, cx);
        let grid = self.grid;
        self.sync(cx);
        if self.grid != grid {
            // The engine changed its own size (DECCOLM): start the fit-back
            // from this frame, not from a later one that may never come.
            self.track_size(bounds.size, cx);
        }
        self.check_link_rows();

        let text_system = window.text_system().clone();
        let alpha = self.paint_alpha();
        let how = RowLook {
            metrics: &self.metrics,
            alpha,
            ligatures: self.options.ligatures,
            transparent_black: self.options.transparent_black,
        };
        let (colors, cache) = (&self.colors, &mut self.cache);
        let rows: Vec<Rc<ShapedRow>> = self
            .rows
            .iter()
            .map(|snap| {
                cache.get_or_shape(snap.key, || {
                    shape_row(&snap.row, colors, &how, &text_system)
                })
            })
            .collect();
        cache.end_frame();

        let mut background = rgb_to_rgba(self.colors.background);
        background.a = self.opacity;
        let cursor = self.cursor_paint(bounds.origin, window);
        let cursor = self.blink(cursor, cx);
        self.cursor_drawn = (
            cursor.is_some(),
            matches!(cursor, Some(CursorPaint::Hollow { .. })),
        );
        let mut overlay = self.overlay_paint(bounds.origin);
        self.find_overlay(bounds.origin, &mut overlay, window);
        overlay.link_underlines = self.link_underlines(bounds.origin);
        self.image_overlay(bounds.origin, &mut overlay);
        // Images evicted while off screen and shown again decode again.
        self.kitty_decode(cx);
        Frame {
            rows,
            cell: self.cell_size(),
            background: background.into(),
            cursor,
            marked: self.marked_paint(bounds.origin, window),
            overlay,
            program_mouse: self.program_tracks_mouse(),
            pointing: self.hovered_link().is_some(),
            hitbox: None,
            scrollbar: None,
            scrollbar_hitbox: None,
        }
    }

    /// The scrollbar for this frame, in an element at `bounds` (the pane's
    /// terminal area, padding included): `None` when it does not show
    /// (never poked, faded out, no history, the alternate screen). Asks
    /// for frames while it fades and for one when the fade out starts.
    pub(crate) fn prepare_scrollbar(
        &mut self,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<ScrollbarPaint> {
        let now = cx.background_executor().now();
        let sb = &mut self.scrollbar;
        // Held by the pointer: it stays.
        if sb.hovered || sb.drag.is_some() {
            sb.poked = true;
        }
        if std::mem::take(&mut sb.poked) {
            match &mut sb.fade {
                Some(fade) => fade.poke(now),
                None => sb.fade = Some(Fade::new(now)),
            }
        }
        let track = Bounds::new(
            point(
                bounds.right() - px(bar::SCROLLBAR_INSET + bar::SCROLLBAR_WIDTH),
                bounds.top() + px(bar::SCROLLBAR_INSET),
            ),
            size(
                px(bar::SCROLLBAR_WIDTH),
                (bounds.size.height - px(2.0 * bar::SCROLLBAR_INSET)).max(px(0.0)),
            ),
        );
        let geometry = bar::thumb(
            usize::from(self.grid.1),
            self.last_history,
            self.offset,
            f32::from(track.size.height),
            bar::SCROLLBAR_MIN_THUMB,
        );
        let (Some(fade), Some(geometry), false) = (sb.fade, geometry, self.alt_screen) else {
            *sb = ScrollbarState::default();
            return None;
        };
        if fade.done(now) {
            *sb = ScrollbarState::default();
            return None;
        }
        if fade.animating(now) {
            let id = cx.entity_id();
            window.on_next_frame(move |_, cx| cx.notify(id));
        }
        let hide_at = fade.hide_at();
        if now < hide_at && sb.timer.as_ref().map(|(at, _)| *at) != Some(hide_at) {
            let wait = hide_at - now;
            let timer = cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                cx.background_executor().timer(wait).await;
                this.update(cx, |_, cx| cx.notify()).ok();
            });
            sb.timer = Some((hide_at, timer));
        }
        let thumb = Bounds::new(
            point(track.left(), track.top() + px(geometry.top)),
            size(px(bar::SCROLLBAR_WIDTH), px(geometry.height)),
        );
        let hit = Bounds::new(
            point(bounds.right() - px(bar::SCROLLBAR_HIT_WIDTH), track.top()),
            size(px(bar::SCROLLBAR_HIT_WIDTH), track.size.height),
        );
        let held = sb.hovered || sb.drag.is_some();
        let mut color = self.thumb_color;
        color.a *= if held {
            bar::THUMB_HOVER_ALPHA
        } else {
            bar::THUMB_ALPHA
        } * fade.alpha(now);
        // A dimmed pane's thumb dims as its text does.
        color.a *= self.paint_alpha();
        let paint = ScrollbarPaint {
            track,
            thumb,
            color,
            hit,
        };
        self.scrollbar.drawn = Some(paint);
        Some(paint)
    }

    /// A press on the scrollbar's strip while it shows: the primary
    /// button grabs the thumb, or pages towards the press on the empty
    /// track. Returns whether the press was the scrollbar's (any button on
    /// the strip is, so none reaches the program).
    pub(crate) fn scrollbar_down(
        &mut self,
        event: &gpui::MouseDownEvent,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(paint) = self.scrollbar.drawn else {
            return false;
        };
        if !paint.hit.contains(&event.position) {
            return false;
        }
        if event.button == gpui::MouseButton::Left {
            let y = event.position.y;
            if y >= paint.thumb.top() && y < paint.thumb.bottom() {
                self.scrollbar.drag = Some(y - paint.thumb.top());
            } else {
                let page = isize::try_from(self.grid.1).unwrap_or(1).max(1);
                self.scroll_lines(if y < paint.thumb.top() { page } else { -page });
            }
            cx.notify();
        }
        true
    }

    /// The pointer moved: drags the thumb (returns `true`, the move is the
    /// scrollbar's), or tracks whether it is over the thumb.
    pub(crate) fn scrollbar_move(
        &mut self,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(paint) = self.scrollbar.drawn else {
            return self.scrollbar.drag.is_some();
        };
        if let Some(grab) = self.scrollbar.drag {
            let history = self.pane.engine().history_len();
            let top = position.y - grab - paint.track.top();
            let target = bar::offset_for_top(
                f32::from(top),
                f32::from(paint.thumb.size.height),
                f32::from(paint.track.size.height),
                history,
            );
            let delta = target as isize - self.offset as isize;
            if delta != 0 {
                self.scroll_lines(delta);
                cx.notify();
            }
            return true;
        }
        let over = paint.thumb.contains(&position);
        if over != self.scrollbar.hovered {
            self.scrollbar.hovered = over;
            cx.notify();
        }
        false
    }

    /// Whether the thumb is being dragged.
    pub(crate) fn scrollbar_dragging(&self) -> bool {
        self.scrollbar.drag.is_some()
    }

    /// A release ends a thumb drag; returns whether there was one.
    pub(crate) fn scrollbar_up(&mut self, cx: &mut Context<Self>) -> bool {
        if self.scrollbar.drag.take().is_some() {
            cx.notify();
            return true;
        }
        false
    }

    /// An inline image arrived. Its size comes from the header alone. The
    /// engine fitted it already when it knew the cell size (`fit`);
    /// otherwise an engine hold is answered here, within the frame. The
    /// full decode runs on the background executor. An image Kimbo cannot
    /// draw prints its fallback line where it was (or, with no hold to
    /// answer, at the cursor).
    fn inline_image(
        &mut self,
        img: crate::engine::InlineImage,
        fit: Option<images::ImageFit>,
        released: &mut Vec<EngineEvent>,
        cx: &mut Context<Self>,
    ) {
        let args = images::parse_args(&img.args);
        let mut engine = self.pane.engine();
        let (px, cells) = match fit {
            Some(images::ImageFit::Refused) => return,
            Some(images::ImageFit::Placed(placed)) => (placed.px, placed.cells),
            None => {
                let (cols, rows) = engine.size();
                let cell = image_cell(&self.metrics);
                let held = engine.image_hold() == Some(img.token);
                match images::fit(&args, &img.data, img.too_large, cell, cols, rows) {
                    Ok(placed) => {
                        if held {
                            engine.advance_for_image(img.token, placed.cells.1, None);
                            engine.drain_events(released);
                        }
                        (placed.px, placed.cells)
                    }
                    Err(line) => {
                        if held {
                            engine.advance_for_image(img.token, 0, Some(&line));
                        } else {
                            engine.feed(fallback_bytes(&line).as_slice());
                        }
                        engine.drain_events(released);
                        return;
                    }
                }
            }
        };
        // Rows that left meanwhile free their images before this one counts.
        let mut dropped = if engine.alt_screen() {
            Vec::new()
        } else {
            self.images.retain(|id| engine.row_y(id).is_some())
        };
        drop(engine);

        let token = img.token;
        let preserve_aspect = args.preserve_aspect;
        let data = img.data;
        let reserve = data.len();
        let decode_args = args.clone();
        let decoding = cx
            .background_executor()
            .spawn(async move { images::decode(&data, &decode_args) });
        let task = cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let result = decoding.await;
            this.update(cx, |view, cx| view.image_decoded(token, &args, result, cx))
                .ok();
        });
        dropped.extend(self.images.place(PlacedImage {
            token,
            anchor: img.anchor,
            col: img.col,
            cells,
            px,
            preserve_aspect,
            image: None,
            decoding: Some(task),
            reserve,
        }));
        for image in dropped {
            cx.drop_image(image, None);
        }
    }

    /// The decode of image `token` finished.
    fn image_decoded(
        &mut self,
        token: u64,
        args: &images::ImageArgs,
        result: Result<images::DecodedImage, Refusal>,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(decoded) => {
                if let Err(image) = self.images.decoded(token, decoded.rgba, decoded.px) {
                    // Dropped while it decoded.
                    cx.drop_image(image, None);
                    return;
                }
            }
            Err(refusal) => {
                // Measured, then refused (corrupt past its header): the
                // fallback line goes at the cursor.
                if self.images.take(token).is_none() {
                    return;
                }
                let mut engine = self.pane.engine();
                engine.feed(fallback_bytes(&images::fallback_line(args, refusal, None)).as_slice());
                engine.drain_events(&mut self.events);
            }
        }
        if self.visible {
            cx.notify();
        }
    }

    /// Starts the decodes of the kitty images a placement shows and that
    /// have no pixels yet, on the background executor.
    fn kitty_decode(&mut self, cx: &mut Context<Self>) {
        for img in self.kitty.take_wanted() {
            let (id, generation) = (img.id, img.generation);
            let decoding = cx
                .background_executor()
                .spawn(async move { images::kitty::decode(&img) });
            let task = cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                let result = decoding.await;
                this.update(cx, |view, cx| {
                    if let Err(image) = view.kitty.decoded(id, generation, result) {
                        // Dropped while it decoded.
                        cx.drop_image(image, None);
                    } else if view.visible {
                        cx.notify();
                    }
                })
                .ok();
            });
            self.kitty.decoding(id, generation, task);
        }
    }

    /// The decoded images on screen for this frame, at their anchor rows'
    /// current place; none on the other screen.
    fn image_overlay(&mut self, origin: Point<Pixels>, overlay: &mut OverlayPaint) {
        if self.images.is_empty() && self.kitty.is_empty() {
            self.drawn_images.clear();
            return;
        }
        let engine = self.pane.engine();
        let mut paints = self.images.paints(
            |id| engine.row_y(id),
            self.drawn_offset,
            self.grid.1,
            origin,
            self.cell_size(),
        );
        if !self.kitty.is_empty() {
            let rows: Vec<&RenderRow> = self.rows.iter().map(|snap| &snap.row).collect();
            let (w, h) = self.metrics.cell_px();
            paints.extend(self.kitty.paints(
                &rows,
                |id| engine.row_y(id),
                self.drawn_offset,
                origin,
                self.cell_size(),
                (u32::from(w), u32::from(h)),
            ));
        }
        drop(engine);
        self.drawn_images = paints
            .iter()
            .map(|p| p.clip.map_or(p.bounds, |c| c.intersect(&p.bounds)))
            .collect();
        let alpha = self.paint_alpha();
        if alpha < 1.0 {
            let mut veil = rgb_to_rgba(self.colors.background);
            veil.a = 1.0 - alpha;
            overlay.image_veil = Some(veil.into());
        }
        overlay.images = paints;
    }

    /// The selection's rectangles for this frame, from its span computed
    /// once (engine row `y` is drawn at screen row `y + drawn_offset`).
    /// Nothing is done without a selection. A selection whose span is gone
    /// is dropped: its rows left the buffer (evicted, or the other screen
    /// is shown), or a finished one covers nothing; during a drag an empty
    /// one stays while its rows are there.
    fn overlay_paint(&mut self, origin: Point<Pixels>) -> OverlayPaint {
        let Some(selection) = self.selection.as_ref() else {
            self.overlay_rows.clear();
            return OverlayPaint::default();
        };
        let engine = self.pane.engine();
        let span = selection.span(&**engine);
        let rows_gone = span.is_none()
            && (kimbo_core::text::locate(&**engine, selection.anchor.at).is_none()
                || kimbo_core::text::locate(&**engine, selection.head.at).is_none());
        drop(engine);
        let Some(span) = span else {
            if rows_gone || !self.is_selecting() {
                self.drop_selection();
            }
            self.overlay_rows.clear();
            return OverlayPaint::default();
        };
        if self
            .find
            .as_ref()
            .and_then(|f| f.current_match())
            .is_some_and(|m| self.selection_is_match(m))
        {
            // Find selects the current match; it shows in
            // `match-current`, not under the selection colour.
            self.overlay_rows.clear();
            return OverlayPaint {
                selection_color: self.selection_color,
                ..OverlayPaint::default()
            };
        }
        let (rects, screen_rows) = overlay::selection_rects(
            &span,
            self.grid.0,
            self.drawn_viewport(),
            origin,
            self.cell_size(),
        );
        let mut color = self.selection_color;
        color.a *= self.paint_alpha();
        self.overlay_rows = screen_rows;
        OverlayPaint {
            selection: rects,
            selection_color: color,
            ..OverlayPaint::default()
        }
    }

    /// The offset that keeps a scrolled back viewport on the rows it showed,
    /// now that history holds `history` rows.
    ///
    /// With stable row ids the top row's id is looked up, starting where
    /// history growth puts it and searching outwards: this also holds when
    /// the scrollback is full (old rows evicted, history no longer growing)
    /// and across a resize (reflow). If the row is gone it was evicted (the
    /// viewport goes to the oldest row), or after a resize the estimate
    /// stays. Without row ids only growth counts: once the scrollback is
    /// full the offset stays and the rows under the viewport move up with
    /// the output, and a resize keeps the offset.
    fn follow_rows(
        &self,
        engine: &dyn crate::engine::TerminalEngine,
        history: usize,
        resized: bool,
    ) -> usize {
        let grown = history.saturating_sub(self.last_history);
        let shrunk = self.last_history.saturating_sub(history);
        // The anchor is the top row of the last frame, at `drawn_offset`
        // then; a scroll by the user since that frame moves the viewport
        // on from wherever that row is now.
        let estimate = (self.drawn_offset + grown).saturating_sub(shrunk);
        let scrolled = self.offset as isize - self.drawn_offset as isize;
        let moved = |at: usize| usize::try_from(at as isize + scrolled).unwrap_or(0);
        let anchor = self
            .rows
            .first()
            .map(|snap| snap.row.id)
            .or(self.hidden_anchor)
            .filter(|_| self.drawn_offset > 0 && engine.capabilities().row_ids);
        let Some(anchor) = anchor else {
            return if resized {
                self.offset
            } else {
                self.offset + grown
            };
        };
        if !resized && grown == 0 && scrolled >= 0 && self.drawn_offset >= self.last_history {
            // Already at the oldest row of a full scrollback: it stays
            // there (no search each frame while output evicts rows).
            return history;
        }
        let mut row = RenderRow::default();
        let mut is_anchor = |offset: usize| {
            offset >= 1
                && offset <= history
                && engine.read_row(-(offset as isize), &mut row)
                && row.id == anchor
        };
        // Output moves rows up (a larger offset), a reflow either way. The
        // search reads at most `history + 1` rows, and usually one.
        let mut d = 0;
        while d <= history {
            if is_anchor(estimate + d) {
                return moved(estimate + d);
            }
            if d > 0 && d <= estimate && is_anchor(estimate - d) {
                return moved(estimate - d);
            }
            d += 1;
        }
        if resized {
            moved(estimate)
        } else {
            history
        }
    }

    /// Starts (or restarts) the resize debounce when the grid `content`
    /// holds differs from the last one computed.
    fn track_size(&mut self, content: Size<Pixels>, cx: &mut Context<Self>) {
        if !self.fit_to_window {
            return;
        }
        let want = grid_for(content, self.cell_size());
        if want == self.grid {
            // The size the pane has: nothing to do, and any pending resize
            // to another size is cancelled.
            self.resize_target = Some(want);
            self.resize_task = None;
            self.resize_pending = false;
            return;
        }
        if !self.fitted_once {
            // A new window: fit it at once, before any output is laid out
            // at the launch size, so nothing reflows just after opening.
            self.resize_target = Some(want);
            self.apply_resize(cx);
            return;
        }
        if self.resize_target == Some(want) && self.resize_pending {
            return;
        }
        // A new size, or the engine changed its own size (DECCOLM) with no
        // resize pending: fit it back after the debounce. Replacing the
        // task drops (cancels) the one for the previous size.
        self.resize_target = Some(want);
        self.resize_pending = true;
        self.resize_task = Some(cx.spawn(
            async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                cx.background_executor().timer(RESIZE_DEBOUNCE).await;
                this.update(cx, |view, cx| view.apply_resize(cx)).ok();
            },
        ));
    }

    /// Resizes the pane to the settled size. Damage is then full by the
    /// engine's contract, so the next frame reads every row.
    fn apply_resize(&mut self, cx: &mut Context<Self>) {
        self.resize_pending = false;
        self.fitted_once = true;
        let Some((cols, rows)) = self.resize_target else {
            return;
        };
        if self.grid == (cols, rows) && self.pane.engine().size() == (cols, rows) {
            return;
        }
        if rows != self.grid.1 {
            // A change of the row count ends the selection;
            // a width change keeps it.
            self.drop_selection();
        }
        self.pane.resize(cols, rows, self.metrics.cell_px());
        // The next read finds the viewport's rows again (a reflow changes
        // history, and output may have come since the last read).
        self.resized = true;
        self.grid = (cols, rows);
        cx.notify();
    }

    /// Hides a blinking cursor in its hidden phase and keeps one timer
    /// for the next phase. Only a filled cursor (focused view, active
    /// window) blinks; the hollow one stays steady. Without a blinking
    /// cursor drawn there is no timer.
    fn blink(&mut self, paint: Option<CursorPaint>, cx: &mut Context<Self>) -> Option<CursorPaint> {
        let filled = matches!(
            paint,
            Some(CursorPaint::Block { .. } | CursorPaint::Rect { .. })
        );
        if !filled || !self.cursor.blinking {
            self.blink_timer = None;
            return paint;
        }
        let now = cx.background_executor().now();
        let elapsed = now.saturating_duration_since(self.blink_epoch);
        let phase = elapsed.as_nanos() / CURSOR_BLINK_INTERVAL.as_nanos();
        // A timer still to fire is kept even when the phase moved (input
        // or output restarted it): it draws early once and the next frame
        // sets the timer again, so a flood spawns no task per frame.
        if self.blink_timer.as_ref().is_none_or(|(at, _)| *at <= now) {
            let next = self.blink_epoch
                + CURSOR_BLINK_INTERVAL * u32::try_from(phase + 1).unwrap_or(u32::MAX);
            let wait = next.saturating_duration_since(now);
            let timer = cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                cx.background_executor().timer(wait).await;
                this.update(cx, |_, cx| cx.notify()).ok();
            });
            self.blink_timer = Some((next, timer));
        }
        if phase.is_multiple_of(2) {
            paint
        } else {
            None
        }
    }

    fn cursor_paint(&self, origin: Point<Pixels>, window: &mut Window) -> Option<CursorPaint> {
        let cursor = self.cursor;
        if !cursor.visible {
            return None;
        }
        // The cursor's screen row, moved down by the viewport's offset; off
        // the bottom when scrolled far enough back.
        let row = usize::from(cursor.y).checked_add(self.drawn_offset)?;
        let snap = self.rows.get(row)?;
        let cell = snap.row.cells.get(usize::from(cursor.x));
        let wide = cell.is_some_and(|c| c.width == CellWidth::Wide);
        let cell_size = self.cell_size();
        let width = if wide {
            cell_size.width * 2.0
        } else {
            cell_size.width
        };
        let top_left = point(
            origin.x + cell_size.width * f32::from(cursor.x),
            origin.y + cell_size.height * row as f32,
        );
        let bounds = Bounds::new(top_left, size(width, cell_size.height));
        let alpha = self.paint_alpha();
        let color: Hsla = with_alpha(rgb_to_rgba(self.colors.cursor), alpha).into();
        if !window.is_window_active() || !self.focus_handle.is_focused(window) {
            let mut outline = self.outline;
            outline.a *= alpha;
            return Some(CursorPaint::Hollow {
                bounds,
                color: outline,
            });
        }
        Some(match cursor.shape {
            CursorShape::Block => {
                let mut shape = None;
                let glyph = cell.and_then(|cell| {
                    // A concealed (SGR 8) character stays hidden under
                    // the cursor too.
                    if cell
                        .style
                        .flags
                        .contains(crate::engine::StyleFlags::INVISIBLE)
                    {
                        return None;
                    }
                    let mut text = String::new();
                    match &cell.text {
                        crate::engine::CellText::Empty => return None,
                        crate::engine::CellText::Char(c) => text.push(*c),
                        crate::engine::CellText::Cluster(s) => text.push_str(s),
                    }
                    let on_cursor: Rgba =
                        cell_colors(&cell.style, &self.colors, self.options.transparent_black)
                            .bg
                            .unwrap_or_else(|| rgb_to_rgba(self.colors.background));
                    if let crate::engine::CellText::Char(c) = cell.text {
                        if cell_glyphs::is_drawn(c) {
                            shape = Some((
                                c,
                                Rgba {
                                    a: alpha,
                                    ..on_cursor
                                }
                                .into(),
                            ));
                            return None;
                        }
                    }
                    let flags = cell.style.flags;
                    let run = TextRun {
                        len: text.len(),
                        font: crate::look::cell_font::cell_font(
                            &self.metrics.family,
                            flags.contains(crate::engine::StyleFlags::BOLD),
                            flags.contains(crate::engine::StyleFlags::ITALIC),
                            false,
                        ),
                        color: Rgba {
                            a: alpha,
                            ..on_cursor
                        }
                        .into(),
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    };
                    Some(Box::new(window.text_system().shape_line(
                        text.into(),
                        self.metrics.font_size,
                        &[run],
                        None,
                    )))
                });
                CursorPaint::Block {
                    bounds,
                    color,
                    glyph,
                    shape,
                }
            }
            CursorShape::Bar => CursorPaint::Rect {
                bounds: Bounds::new(top_left, size(px(BAR_CURSOR_WIDTH), cell_size.height)),
                color,
            },
            CursorShape::Underline => CursorPaint::Rect {
                bounds: Bounds::new(
                    point(
                        top_left.x,
                        top_left.y + cell_size.height - px(UNDERLINE_CURSOR_HEIGHT),
                    ),
                    size(width, px(UNDERLINE_CURSOR_HEIGHT)),
                ),
                color,
            },
        })
    }
}

impl Render for TerminalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let preview = self.preview_overlay(window, cx);
        // Copy is handled only while something is selected, so gpui's
        // `is_action_available` (menu item, shortcut) follows the selection.
        let copyable = self.has_selection();
        // The focusable node that takes keys and the paste, copy and select
        // all actions; the element inside draws and handles the mouse.
        div()
            .id("terminal")
            .role(gpui::Role::Terminal)
            .aria_label("Terminal")
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(|view, event: &KeyDownEvent, window, cx| {
                view.key_down(event, window, cx)
            }))
            .on_action(
                cx.listener(|view, _: &crate::Paste, window, cx| view.paste_clipboard(window, cx)),
            )
            .on_action(cx.listener(|view, _: &crate::SelectAll, _, cx| view.select_all(cx)))
            .on_action(
                cx.listener(|view, _: &crate::JumpToPrevPrompt, _, cx| view.jump_prompt(false, cx)),
            )
            .on_action(
                cx.listener(|view, _: &crate::JumpToNextPrompt, _, cx| view.jump_prompt(true, cx)),
            )
            .when(copyable, |node| {
                node.on_action(cx.listener(|view, _: &crate::Copy, _, cx| view.copy_selection(cx)))
            })
            .size_full()
            .flex()
            .flex_col()
            .child(TerminalElement::new(cx.entity()))
            .children(preview)
    }
}

/// The `on-match-current` token as an engine colour (the current match's
/// text is shaped through the row cache with it as the foreground).
fn on_match_current(look: &Look) -> crate::engine::Rgb {
    let c = look.tokens().on_find_match_current;
    crate::engine::Rgb::new(c.r, c.g, c.b)
}

/// The grid `content` holds: whole cells, at least one of each.
pub fn grid_for(content: Size<Pixels>, cell: Size<Pixels>) -> (u16, u16) {
    let fit = |length: Pixels, cell: Pixels| {
        let n = (f32::from(length) / f32::from(cell)).floor();
        if n.is_finite() {
            n.clamp(1.0, f32::from(u16::MAX)) as u16
        } else {
            1
        }
    };
    (
        fit(content.width, cell.width),
        fit(content.height, cell.height),
    )
}

/// Opens a pane for a new tab or split from the [`TerminalLaunch`] global (or the
/// defaults), with its cell size measured for `window`, in `cwd` when given
/// (else the launch's folder). Returns the pane, its font (the launch's,
/// else `look`'s) and the shell the launch names (`None`: `$SHELL`).
///
/// The engine gets `look`'s terminal colours before the pane starts reading
/// the PTY, so a program that asks for them at once (OSC 10, 11) is
/// answered with the theme's, not the engine's defaults.
///
/// `grid` is the size the pane starts at (`None`: the launch's). A split
/// passes the grid its half will hold, so the shell starts at that size
/// rather than being resized on the first frame. `command`: an argv the
/// shell runs first, single-quoted for `sh -c` by `kimbo_terminal` (a
/// Claude branch's `claude --resume <id>`), the shell taking over once it
/// exits.
pub(crate) fn spawn_pane_with(
    window: &Window,
    look: &Look,
    cx: &App,
    cwd: Option<std::path::PathBuf>,
    grid: Option<(u16, u16)>,
    command: Option<Vec<String>>,
) -> anyhow::Result<(Pane, TerminalFont, Option<String>)> {
    spawn_pane_preloaded(window, look, cx, cwd, grid, None, command)
}

/// [`spawn_pane_with`], the engine fed `preload` before the shell starts
/// ([`PaneOptions::preload`]).
pub(crate) fn spawn_pane_preloaded(
    window: &Window,
    look: &Look,
    cx: &App,
    cwd: Option<std::path::PathBuf>,
    grid: Option<(u16, u16)>,
    preload: Option<Vec<u8>>,
    command: Option<Vec<String>>,
) -> anyhow::Result<(Pane, TerminalFont, Option<String>)> {
    let launch = cx
        .try_global::<TerminalLaunch>()
        .cloned()
        .unwrap_or_default();
    let font = launch.font.unwrap_or_else(|| look.font.clone());
    let metrics = CellMetrics::measure(
        window.text_system(),
        &installed_families(cx),
        &font,
        window.scale_factor(),
    );
    let mut options = launch.pane;
    options.cell_px = metrics.cell_px();
    if cwd.is_some() {
        options.cwd = cwd;
    }
    if let Some((cols, rows)) = grid {
        options.cols = cols.max(1);
        options.rows = rows.max(1);
    }
    options.preload = preload;
    if command.is_some() {
        options.command = command;
    }
    let shell = options.shell.clone();
    let mut engine = options.create_engine();
    engine.set_theme_colors(&EngineColors::from_tokens(look.tokens(), look.base()));
    let pane = Pane::spawn(engine, options)?;
    Ok((pane, font, shell))
}
