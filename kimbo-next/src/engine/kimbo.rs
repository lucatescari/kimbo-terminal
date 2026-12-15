//! [`KimboVtEngine`]: Kimbo's own engine, `crates/kimbo-vt`, behind the
//! [`TerminalEngine`] trait.

use kimbo_vt::{
    clipboard_reply, ClipboardTarget, ColorScheme, Config, CursorStyle, Damage, Event, Mode,
};

use super::keys::{encode_key_with, encode_paste_with};
use super::mouse::encode_mouse_with;
use super::{
    ClipboardKind, CursorShape, EngineCaps, EngineColors, EngineCursor, EngineDamage, EngineEvent,
    EngineResolvedColors, KeyInput, MouseFormat, MouseInput, MouseTracking, RenderRow, Rgb, RowId,
    TerminalEngine,
};

/// The cell size in pixels until the app passes the real one with
/// [`TerminalEngine::resize`]: a 13 pt monospace cell at 1x, close enough
/// that a size report before the first resize is not absurd.
pub const DEFAULT_CELL_PX: (u16, u16) = (8, 16);

/// The most output kept while an inline image waits for the app to
/// measure it. Past it the engine stops waiting (as if the app answered 0
/// rows), so an app that never answers cannot make it grow without end.
pub const MAX_IMAGE_HOLD: usize = 4 * 1024 * 1024;

/// kimbo-vt as a [`TerminalEngine`].
///
/// It does the engine duties of the stage 1 report itself: cell pixel size,
/// default colours and colour scheme are set in [`KimboVtEngine::new`]; the
/// cell size again on every [`TerminalEngine::resize`], the colours and
/// scheme on every [`TerminalEngine::set_theme_colors`]; and every call that can
/// make the terminal reply or raise events moves those into this engine's
/// own buffers at once.
pub struct KimboVtEngine {
    term: kimbo_vt::Terminal,
    cell_px: (u16, u16),
    pty_out: Vec<u8>,
    events: Vec<EngineEvent>,
    /// Output fed while an inline image waits for the app (see
    /// [`TerminalEngine::advance_for_image`]).
    held: Vec<u8>,
}

impl KimboVtEngine {
    /// A blank `cols` x `rows` terminal keeping `scrollback_lines` of
    /// history, with the built-in dark theme's colours.
    pub fn new(cols: u16, rows: u16, scrollback_lines: usize) -> Self {
        let config = Config {
            scrollback_lines,
            ..Config::default()
        };
        let mut engine = KimboVtEngine {
            term: kimbo_vt::Terminal::new(cols, rows, config),
            cell_px: DEFAULT_CELL_PX,
            pty_out: Vec::new(),
            events: Vec::new(),
            held: Vec::new(),
        };
        // Stage 1 duties before the first PTY read: cell size (size
        // reports), then colours and colour scheme (OSC 10 to 12, DSR 996).
        engine
            .term
            .set_cell_pixel_size(DEFAULT_CELL_PX.0, DEFAULT_CELL_PX.1);
        engine.set_theme_colors(&EngineColors::default());
        engine
    }

    /// The kimbo-vt terminal, for reads the trait does not cover yet
    /// (row text by id, prompt marks, links).
    pub fn terminal(&self) -> &kimbo_vt::Terminal {
        &self.term
    }

    /// Move the terminal's replies and events into this engine's buffers.
    fn drain_terminal(&mut self) {
        let replies = self.term.take_pty_output();
        if self.pty_out.is_empty() {
            self.pty_out = replies;
        } else {
            self.pty_out.extend_from_slice(&replies);
        }
        for event in self.term.drain_events() {
            let mapped = match event {
                Event::Title(t) => EngineEvent::Title(t),
                Event::Cwd(c) => EngineEvent::Cwd(c),
                Event::Bell => EngineEvent::Bell,
                Event::Clipboard { target, data } => EngineEvent::Clipboard {
                    kind: clipboard_kind(target),
                    data,
                },
                // The app has no clipboard read permission yet: answer as
                // Ghostty answers a denied read (empty data), so the
                // program does not wait for a reply that never comes.
                Event::ClipboardRequest { target, terminator } => {
                    self.pty_out
                        .extend_from_slice(&clipboard_reply(target, &[], terminator));
                    continue;
                }
                Event::Notification { title, body } => EngineEvent::Notification { title, body },
                Event::ColorsChanged => EngineEvent::ColorsChanged,
                Event::RenderHold(on) => EngineEvent::RenderHold(on),
                Event::InlineImage(img) => EngineEvent::InlineImage(img),
                // Prompt marks are read from the terminal, progress and
                // pointer shapes have no consumer yet.
                Event::Prompt(_) | Event::Progress(_) | Event::MouseShape(_) => continue,
            };
            self.events.push(mapped);
        }
    }
}

fn clipboard_kind(target: ClipboardTarget) -> ClipboardKind {
    match target {
        ClipboardTarget::Standard => ClipboardKind::Standard,
        ClipboardTarget::Selection => ClipboardKind::Selection,
        ClipboardTarget::Primary => ClipboardKind::Primary,
    }
}

impl TerminalEngine for KimboVtEngine {
    fn feed(&mut self, bytes: &[u8]) {
        if let Some(id) = self.term.image_hold() {
            self.held.extend_from_slice(bytes);
            if self.held.len() > MAX_IMAGE_HOLD {
                log::warn!("no answer for an inline image; output resumes");
                self.advance_for_image(id, 0);
            }
            return;
        }
        let used = self.term.feed_pausing(bytes);
        if used < bytes.len() {
            self.held.extend_from_slice(&bytes[used..]);
        }
        self.drain_terminal();
    }

    fn resize(&mut self, cols: u16, rows: u16, cell_px: (u16, u16)) {
        self.cell_px = cell_px;
        // Always with the cell size: a font change resizes the cell, and
        // this also sends the in-band resize report (mode 2048).
        self.term
            .resize_with_cell_size(cols, rows, u32::from(cell_px.0), u32::from(cell_px.1));
        self.drain_terminal();
    }

    fn size(&self) -> (u16, u16) {
        self.term.size()
    }

    fn take_damage(&mut self) -> EngineDamage {
        match self.term.take_damage() {
            Damage::Full => EngineDamage::Full,
            Damage::Rows(rows) => EngineDamage::Rows(rows),
        }
    }

    fn read_row(&self, y: isize, out: &mut RenderRow) -> bool {
        self.term.read_row(y, out)
    }

    fn history_len(&self) -> usize {
        self.term.history_len()
    }

    fn row_id_at(&self, y: isize) -> Option<RowId> {
        let at = usize::try_from(self.term.history_len() as isize + y).ok()?;
        // kimbo-vt counts scrollback and active area together; past the
        // screen's last row it has no row.
        self.term.row_id_at(at)
    }

    fn row_y(&self, id: RowId) -> Option<isize> {
        let at = self.term.row_y(id)?;
        Some(at as isize - self.term.history_len() as isize)
    }

    fn hyperlink_uri(&self, id: u32) -> Option<String> {
        self.term.hyperlink_by_id(id).map(|link| link.uri)
    }

    fn prompt_starts(&self) -> Vec<isize> {
        let history = self.term.history_len() as isize;
        self.term
            .prompt_starts()
            .filter_map(|id| Some(self.term.row_y(id)? as isize - history))
            .collect()
    }

    fn alt_screen(&self) -> bool {
        self.term.alt_screen_active()
    }

    fn cursor(&self) -> EngineCursor {
        let c = self.term.cursor();
        EngineCursor {
            x: c.x,
            y: c.y,
            visible: c.visible,
            shape: match c.style {
                CursorStyle::Block => CursorShape::Block,
                CursorStyle::Underline => CursorShape::Underline,
                CursorStyle::Bar => CursorShape::Bar,
            },
            blinking: c.blinking,
        }
    }

    fn take_pty_output(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.pty_out)
    }

    fn drain_events(&mut self, out: &mut Vec<EngineEvent>) {
        out.append(&mut self.events);
    }

    fn synchronized(&self) -> bool {
        self.term.synchronized()
    }

    fn end_synchronized(&mut self) {
        // The renderer's side of kimbo-vt's hold contract: the mode is
        // cleared without an event.
        self.term.end_synchronized_output();
    }

    fn encode_key(&self, key: &KeyInput, out: &mut Vec<u8>) -> bool {
        encode_key_with(key, self.term.key_options(), out)
    }

    fn encode_paste(&self, text: &str, out: &mut Vec<u8>) {
        encode_paste_with(text, self.term.paste_options().bracketed, out);
    }

    fn encode_mouse(&self, ev: &MouseInput, out: &mut Vec<u8>) -> bool {
        encode_mouse_with(
            ev,
            self.term.mouse_tracking(),
            self.term.mouse_format(),
            self.cell_px,
            self.term.size(),
            out,
        )
    }

    fn mouse_mode(&self) -> (MouseTracking, MouseFormat) {
        (self.term.mouse_tracking(), self.term.mouse_format())
    }

    fn alternate_scroll(&self) -> bool {
        self.term.alt_screen_active() && self.term.modes().get(Mode::MouseAlternateScroll)
    }

    fn set_theme_colors(&mut self, colors: &EngineColors) {
        self.term.set_default_foreground(Some(colors.foreground));
        self.term.set_default_background(Some(colors.background));
        self.term.set_default_cursor_color(Some(colors.cursor));
        let mut palette = *self.term.palette().defaults();
        palette[..16].copy_from_slice(&colors.ansi);
        self.term.set_default_palette(palette);
        self.term.set_color_scheme(if colors.dark {
            ColorScheme::Dark
        } else {
            ColorScheme::Light
        });
        self.drain_terminal();
    }

    fn colors(&self) -> EngineResolvedColors {
        let p = self.term.palette();
        // set_theme_colors always sets all three defaults, so these are
        // only `None` if that ever changes; fall back like a renderer would.
        let foreground = p.foreground().unwrap_or(Rgb::new(0xff, 0xff, 0xff));
        EngineResolvedColors {
            foreground,
            background: p.background().unwrap_or(Rgb::new(0, 0, 0)),
            cursor: p.cursor().unwrap_or(foreground),
            palette: *p.colors(),
        }
    }

    fn set_visible(&mut self, visible: bool) {
        self.term.set_visible(visible);
        self.drain_terminal();
    }

    fn hibernate(&mut self) -> usize {
        self.term.compress_cold()
    }

    fn memory_bytes(&self) -> usize {
        self.term.memory_bytes()
    }

    fn capabilities(&self) -> EngineCaps {
        EngineCaps {
            row_ids: true,
            prompt_marks: true,
            cwd_osc7: true,
            compression: true,
        }
    }

    fn clear_buffer(&mut self) {
        self.term.clear_buffer();
        self.drain_terminal();
    }

    fn image_hold(&self) -> Option<RowId> {
        self.term.image_hold()
    }

    fn advance_for_image(&mut self, id: RowId, rows: u16) {
        if !self.term.advance_for_image(id, rows) {
            return;
        }
        // Feed what waited; another image in it may start a new hold.
        let held = std::mem::take(&mut self.held);
        self.feed(&held);
        if self.held.is_empty() {
            // Keep the allocation for the next hold unless it was large.
            self.held = held;
            self.held.clear();
            self.held.shrink_to(64 * 1024);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A row pushed out of a small scrollback stops resolving.
    #[test]
    fn evicted_rows_stop_resolving() {
        let mut e = KimboVtEngine::new(80, 5, 20);
        e.feed(b"first\r\n");
        let id = e.row_id_at(0).expect("row 0 has an id");
        assert_eq!(e.row_y(id), Some(0));
        for i in 0..100 {
            e.feed(format!("line {i}\r\n").as_bytes());
        }
        assert_eq!(e.row_y(id), None, "the row was evicted");
    }
}
