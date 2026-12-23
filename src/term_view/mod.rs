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

mod appearance;
pub mod cell_glyphs;
mod cursor;
pub mod element;
mod finding;
pub mod ime;
pub mod input;
mod launch;
pub mod link_hover;
mod link_reading;
pub mod menu;
pub mod overlay;
mod pictures;
mod preview;
pub mod row_cache;
pub mod scrollbar;
mod scrolling;
pub mod selecting;
mod sizing;
mod syncing;
mod viewport;

use std::rc::Rc;
use std::time::Instant;

use gpui::prelude::*;
use gpui::{
    div, AsyncApp, Bounds, EventEmitter, FocusHandle, Hsla, KeyDownEvent, Pixels, Point, Size,
    Subscription, Task, WeakEntity, Window,
};
use kimbo_config::look::TerminalFont;

use crate::engine::{
    CellWidth, EngineColors, EngineCursor, EngineEvent, EngineResolvedColors, RowId,
};
use crate::images::kitty::KittyImages;
use crate::images::paint::PaneImages;
use crate::look::fonts::installed_families;
use crate::look::{Look, TokenKey};
use crate::pane::{Pane, PaneOptions, PaneState};
use crate::term_view::scrollbar::ScrollbarPaint;

pub use crate::look::cell_font::{CellMetrics, FALLBACK_FAMILY};
pub(crate) use cursor::CursorPaint;
pub use cursor::BAR_CURSOR_WIDTH;
pub use cursor::CURSOR_BLINK_INTERVAL;
pub use cursor::HOLLOW_CURSOR_BORDER;
pub use cursor::UNDERLINE_CURSOR_HEIGHT;
pub use element::TerminalElement;
pub use finding::{FindStatus, FindStep, FIND_REFRESH};
pub(crate) use launch::spawn_pane_preloaded;
pub(crate) use launch::spawn_pane_with;
pub use launch::TerminalLaunch;
pub use launch::TerminalOptions;
pub use link_hover::HoveredLink;
pub use overlay::OverlayPaint;
pub use row_cache::{RowCache, ShapedRow};
pub use sizing::grid_for;
pub use sizing::RESIZE_DEBOUNCE;
pub use syncing::SYNC_HOLD_TIMEOUT;

use appearance::on_match_current;
use pictures::image_cell;
use row_cache::{rgb_to_rgba, shape_row, RowLook};
use scrolling::ScrollbarState;
use syncing::SnapRow;
use viewport::Viewport;

/// The key context of a focused terminal, for key bindings (`cmd-v`).
pub const KEY_CONTEXT: &str = "Terminal";

/// Escape closes an open find bar. While none is open the action has no
/// handler, so Escape reaches the program.
pub fn key_bindings() -> Vec<gpui::KeyBinding> {
    let close = crate::ui::find_bar::CloseFind;
    vec![gpui::KeyBinding::new("escape", close, Some(KEY_CONTEXT))]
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
    /// The user pasted this text, and its line breaks would press Return
    /// in the program: the window asks first. Nothing was sent.
    PasteQuestion(String),
    /// The user opened this file to read it.
    Document(kimbo_core::reading::Target),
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
    /// The file link the context menu was opened on.
    menu_link: Option<link_hover::HoveredLink>,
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
            mouse: input::MouseState::default(),
            selection: None,
            select_state: selecting::SelectState::default(),
            overlay_rows: Vec::new(),
            links: link_hover::LinkState::default(),
            menu_link: None,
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

    pub fn pane(&self) -> &Pane {
        &self.pane
    }

    /// Focus this to send keys to the pane.
    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus_handle
    }

    pub fn row_cache(&self) -> &RowCache {
        &self.cache
    }

    /// Turns the prompt jumps on or off for this view alone (a test seam;
    /// the settings set it for every view through [`Self::set_options`]).
    pub fn set_shell_integration(&mut self, on: bool) {
        self.options.shell_integration = on;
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

    /// Drops every shaped row; the next frame shapes the screen again.
    pub fn clear_row_cache(&mut self) {
        self.cache.clear();
    }

    pub fn frames_drawn(&self) -> u64 {
        self.frames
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
        // After the overlay, which says which images are on screen.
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
            .on_action(cx.listener(|view, _: &crate::ReadInKimbo, _, cx| view.read_link(cx)))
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
