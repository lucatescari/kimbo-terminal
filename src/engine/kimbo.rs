//! [`KimboVtEngine`]: Kimbo's own engine, `crates/kimbo-vt`, behind the
//! [`TerminalEngine`] trait.

use std::time::{Duration, Instant};

use kimbo_vt::{
    clipboard_reply, ClipboardTarget, ColorScheme, Config, CursorStyle, Damage, Event, Mode,
    PromptEvent,
};

use super::keys::{encode_key_with, encode_paste_with};
use super::mouse::encode_mouse_with;
use super::{
    ClipboardKind, CommandEvent, CursorShape, EngineCaps, EngineColors, EngineCursor, EngineDamage,
    EngineEvent, EngineResolvedColors, KeyInput, MouseFormat, MouseInput, MouseTracking, RenderRow,
    Rgb, RowId, TerminalEngine,
};
use crate::images::{self, ImageFit};
use kimbo_core::grid::Grid;

/// The cell size in pixels until the app passes the real one with
/// [`TerminalEngine::resize`]: a 13 pt monospace cell at 1x, close enough
/// that a size report before the first resize is not absurd.
pub(super) const DEFAULT_CELL_PX: (u16, u16) = (8, 16);

/// The most output kept while an inline image waits for the app to
/// measure it. Past it the engine stops waiting: every hold in the kept
/// output is released with 0 rows and it is fed straight through, so an app
/// that never answers cannot make it grow without end.
pub const MAX_IMAGE_HOLD: usize = 4 * 1024 * 1024;

/// How long an inline image may hold output before the engine releases it
/// with 0 rows by itself (see [`TerminalEngine::expire_image_hold`]), so a
/// query behind it is answered even in a pane nobody draws.
pub const IMAGE_HOLD_TIMEOUT: Duration = Duration::from_millis(100);

/// Held output capacity kept once it has drained.
const KEEP_HELD_CAPACITY: usize = 64 * 1024;

/// kimbo-vt as a [`TerminalEngine`].
///
/// It does the engine duties itself: cell pixel size,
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
    /// How much of `held` was fed already. `held[held_pos..]` waits.
    held_pos: usize,
    /// When the current hold began.
    hold_started: Option<Instant>,
    /// The view's cell size in logical pixels, once it told us.
    image_cell: Option<(f32, f32)>,
    /// The answer to the hold in effect, fitted here: image token, rows,
    /// fallback line.
    answer: Option<(u64, u16, Option<String>)>,
}

/// What XTVERSION (`CSI > q`) answers: the app and its version, as
/// Ghostty answers `ghostty 1.4.0`, not the engine crate's own name.
/// Read from the bundle once.
pub(super) fn xtversion_name() -> &'static str {
    static NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    NAME.get_or_init(|| format!("kimbo {}", crate::version::current().version))
}

impl KimboVtEngine {
    /// A blank `cols` x `rows` terminal keeping `scrollback_lines` of
    /// history, with the built-in dark theme's colours.
    pub fn new(cols: u16, rows: u16, scrollback_lines: usize) -> Self {
        let config = Config {
            scrollback_lines,
            // Image files a program names (kitty graphics `t=f`, `t=t`),
            // as the Ghostty app does.
            kitty_graphics_files: true,
            xtversion: Some(xtversion_name().to_string()),
            ..Config::default()
        };
        let mut engine = KimboVtEngine {
            term: kimbo_vt::Terminal::new(cols, rows, config),
            cell_px: DEFAULT_CELL_PX,
            pty_out: Vec::new(),
            events: Vec::new(),
            held: Vec::new(),
            held_pos: 0,
            hold_started: None,
            image_cell: None,
            answer: None,
        };
        // Before the first PTY read: cell size (size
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

    /// Feed `bytes` until an image holds output or they run out; returns
    /// the bytes used. With `release_all`, every hold is answered with 0
    /// rows at once and everything is fed.
    fn feed_until_hold(term: &mut kimbo_vt::Terminal, bytes: &[u8], release_all: bool) -> usize {
        let mut used = 0;
        loop {
            used += term.feed_pausing(&bytes[used..]);
            match term.image_hold() {
                Some(id) if release_all => {
                    term.advance_for_image(id, 0, None);
                }
                _ => return used,
            }
            if used == bytes.len() {
                return used;
            }
        }
    }

    /// Feed the held output from where it stopped, in place, until a new
    /// hold or its end.
    fn feed_held(&mut self, release_all: bool) {
        let pending = &self.held[self.held_pos..];
        self.held_pos += Self::feed_until_hold(&mut self.term, pending, release_all);
        if self.held_pos == self.held.len() {
            self.held.clear();
            self.held_pos = 0;
            self.held.shrink_to(KEEP_HELD_CAPACITY);
        } else if self.held_pos > self.held.len() / 2 {
            // Drop what was fed once it is most of the buffer, so each byte
            // is moved at most a few times.
            self.held.drain(..self.held_pos);
            self.held_pos = 0;
        }
        self.hold_started = self.term.image_hold().map(|_| Instant::now());
        self.drain_terminal();
    }

    /// Fits `img` when the engine waits on it and knows the cell size, and
    /// keeps the answer for [`Self::answer_holds`].
    fn fit_held(&mut self, img: &kimbo_vt::InlineImage) -> Option<ImageFit> {
        let cell = self.image_cell?;
        if self.term.image_hold() != Some(img.token) {
            return None;
        }
        let (cols, rows) = self.term.size();
        let args = images::parse_args(&img.args);
        let (fit, height, line) =
            match images::fit(&args, &img.data, img.too_large, cell, cols, rows) {
                Ok(placed) => (ImageFit::Placed(placed), placed.cells.1, None),
                Err(line) => (ImageFit::Refused, 0, Some(line)),
            };
        self.answer = Some((img.token, height, line));
        Some(fit)
    }

    /// Answers the holds fitted here, and those of the images in the output
    /// they kept, one after the other.
    fn answer_holds(&mut self) {
        while let Some((id, rows, line)) = self.answer.take() {
            if !self.term.advance_for_image(id, rows, line.as_deref()) {
                break;
            }
            self.feed_held(false);
        }
    }

    /// Keep `bytes` behind the hold, growing the buffer at most to
    /// [`MAX_IMAGE_HOLD`] (the caller checked they fit).
    fn hold_bytes(&mut self, bytes: &[u8]) {
        let needed = self.held.len() + bytes.len();
        if needed > self.held.capacity() {
            self.held.drain(..self.held_pos);
            self.held_pos = 0;
            let needed = self.held.len() + bytes.len();
            let cap = (self.held.capacity() * 2).min(MAX_IMAGE_HOLD).max(needed);
            self.held.reserve_exact(cap - self.held.len());
        }
        self.held.extend_from_slice(bytes);
    }

    /// Move the terminal's replies and events into this engine's buffers.
    fn drain_terminal(&mut self) {
        let replies = self.term.take_pty_output();
        if self.pty_out.is_empty() {
            self.pty_out = replies;
        } else {
            self.pty_out.extend_from_slice(&replies);
        }
        let events: Vec<Event> = self.term.drain_events().collect();
        for event in events {
            let mapped = match event {
                Event::Title(t) => EngineEvent::Title(t),
                Event::Cwd(c) => EngineEvent::Cwd(c),
                Event::Bell => EngineEvent::Bell,
                // It would only take away what the user copied.
                Event::Clipboard { data, .. } if data.is_empty() => continue,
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
                Event::ProgramStatus(report) => EngineEvent::ProgramStatus(report),
                Event::ColorsChanged => EngineEvent::ColorsChanged,
                Event::RenderHold(on) => EngineEvent::RenderHold(on),
                Event::InlineImage(img) => {
                    let fit = self.fit_held(&img);
                    EngineEvent::InlineImage(img, fit)
                }
                Event::ImagesCleared(tokens) => EngineEvent::ImagesCleared(tokens),
                Event::Prompt(PromptEvent::OutputStart { .. }) => {
                    EngineEvent::Command(CommandEvent::Started)
                }
                Event::Prompt(PromptEvent::CommandEnd { exit_code, .. }) => {
                    EngineEvent::Command(CommandEvent::Ended { exit: exit_code })
                }
                // Prompt rows are read from the terminal; progress and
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

impl Grid for KimboVtEngine {
    fn size(&self) -> (u16, u16) {
        Grid::size(&self.term)
    }

    fn read_row(&self, y: isize, out: &mut RenderRow) -> bool {
        Grid::read_row(&self.term, y, out)
    }

    fn history_len(&self) -> usize {
        Grid::history_len(&self.term)
    }

    fn row_id_at(&self, y: isize) -> Option<RowId> {
        Grid::row_id_at(&self.term, y)
    }

    fn row_y(&self, id: RowId) -> Option<isize> {
        Grid::row_y(&self.term, id)
    }

    fn command_input(&self) -> Option<((isize, u16), (isize, u16))> {
        Grid::command_input(&self.term)
    }

    fn alt_screen(&self) -> bool {
        Grid::alt_screen(&self.term)
    }

    fn cursor_pos(&self) -> (u16, u16) {
        Grid::cursor_pos(&self.term)
    }
}

impl TerminalEngine for KimboVtEngine {
    fn feed(&mut self, bytes: &[u8]) {
        self.term.refill_file_bytes();
        if let Some(id) = self.term.image_hold() {
            if self.held.len() - self.held_pos + bytes.len() <= MAX_IMAGE_HOLD {
                self.hold_bytes(bytes);
                return;
            }
            log::warn!("no answer for inline images; output resumes");
            self.term.advance_for_image(id, 0, None);
            self.feed_held(true);
        }
        let used = Self::feed_until_hold(&mut self.term, bytes, false);
        if used < bytes.len() {
            let rest = &bytes[used..];
            if rest.len() > MAX_IMAGE_HOLD {
                // More than the cap at once: no room to wait.
                let id = self.term.image_hold().expect("feeding stopped at a hold");
                self.term.advance_for_image(id, 0, None);
                Self::feed_until_hold(&mut self.term, rest, true);
            } else {
                self.hold_bytes(rest);
            }
        }
        if self.term.image_hold().is_some() {
            self.hold_started = Some(Instant::now());
        }
        self.drain_terminal();
        self.answer_holds();
    }

    fn resize(&mut self, cols: u16, rows: u16, cell_px: (u16, u16)) {
        self.cell_px = cell_px;
        // Always with the cell size: a font change resizes the cell, and
        // this also sends the in-band resize report (mode 2048).
        self.term
            .resize_with_cell_size(cols, rows, u32::from(cell_px.0), u32::from(cell_px.1));
        self.drain_terminal();
    }

    fn take_damage(&mut self) -> EngineDamage {
        match self.term.take_damage() {
            Damage::Full => EngineDamage::Full,
            Damage::Rows(rows) => EngineDamage::Rows(rows),
        }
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

    fn paste_presses_return(&self, text: &str) -> bool {
        !self.term.paste_options().bracketed && text.contains(['\r', '\n'])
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

    fn drop_decoded(&mut self) {
        self.term.drop_decoded()
    }

    fn memory_bytes(&self) -> usize {
        self.term.memory_bytes() + self.held.capacity()
    }

    fn capabilities(&self) -> EngineCaps {
        EngineCaps {
            row_ids: true,
            prompt_marks: true,
            cwd_osc7: true,
            compression: true,
            kitty_graphics: true,
        }
    }

    fn clear_buffer(&mut self) {
        self.term.clear_buffer();
        self.drain_terminal();
    }

    fn set_cursor_default(&mut self, shape: CursorShape, blinking: bool) {
        let style = match shape {
            CursorShape::Block => CursorStyle::Block,
            CursorShape::Underline => CursorStyle::Underline,
            CursorShape::Bar => CursorStyle::Bar,
        };
        self.term.set_cursor_default(style, blinking);
    }

    fn set_scrollback_lines(&mut self, lines: usize) {
        self.term.set_scrollback_lines(lines);
    }

    fn image_hold(&self) -> Option<u64> {
        self.term.image_hold()
    }

    fn kitty_graphics(&self) -> kimbo_vt::KittyGraphics {
        self.term.kitty_graphics()
    }

    fn kitty_generation(&self) -> u64 {
        self.term.kitty_generation()
    }

    fn advance_for_image(&mut self, id: u64, rows: u16, fallback: Option<&str>) {
        if !self.term.advance_for_image(id, rows, fallback) {
            return;
        }
        // Feed what waited; another image in it may start a new hold.
        self.feed_held(false);
        self.answer_holds();
    }

    fn set_image_cell(&mut self, cell: (f32, f32)) {
        self.image_cell = Some(cell);
    }

    fn expire_image_hold(&mut self, now: Instant) -> Option<Instant> {
        let started = self.hold_started?;
        let deadline = started + IMAGE_HOLD_TIMEOUT;
        if now < deadline {
            return Some(deadline);
        }
        let id = self.term.image_hold()?;
        log::debug!("inline image not measured in time; output resumes");
        self.advance_for_image(id, 0, None);
        self.hold_started.map(|t| t + IMAGE_HOLD_TIMEOUT)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A row pushed out of a small scrollback stops resolving.
    #[test]
    fn xtversion_names_the_app_and_its_version() {
        let mut e = KimboVtEngine::new(80, 5, 20);
        e.feed(b"\x1b[>q");
        let reply = String::from_utf8(e.take_pty_output()).expect("utf-8");
        assert_eq!(
            reply,
            format!("\x1bP>|kimbo {}\x1b\\", crate::version::DEV_VERSION)
        );
    }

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

    /// Inline images split one read into several feeds of the terminal; the
    /// files named in it still share one limit, and the next read has its own.
    #[test]
    fn files_named_in_one_read_share_a_limit() {
        use base64::Engine as _;
        let b64 = |bytes: &[u8]| base64::engine::general_purpose::STANDARD.encode(bytes);
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::new(2, 2)
            .write_to(&mut png, image::ImageFormat::Png)
            .expect("png");
        let mut large = png.into_inner();
        let inline = format!("\x1b]1337;File=inline=1:{}\x07", b64(&large));
        large.resize(15 * 1024 * 1024, 0);
        let path = std::env::temp_dir().join(format!("kimbo-one-read-{}", std::process::id()));
        std::fs::write(&path, large).expect("file");
        let named = b64(path.display().to_string().as_bytes());
        let load = format!("{inline}\x1b_Ga=t,i=1,t=f,f=100;{named}\x1b\\");

        let mut e = KimboVtEngine::new(80, 5, 20);
        e.set_image_cell((8.0, 16.0));
        let mut loaded = |times: usize| {
            e.feed(load.repeat(times).as_bytes());
            let reply = String::from_utf8(e.take_pty_output()).expect("utf-8");
            reply.matches(";OK").count()
        };
        let first = loaded(6);
        let second = loaded(1);
        std::fs::remove_file(&path).ok();
        assert_eq!((first, second), (4, 1));
    }

    /// Output can turn bracketed paste on and leave it on. With shell
    /// integration that lasts until the command ends; a shell that supports
    /// it turns it on again when it reads the next line.
    #[test]
    fn bracketed_paste_left_on_by_a_command_ends_with_it() {
        let mut e = KimboVtEngine::new(80, 5, 20);
        let lines = "one\ntwo";
        e.feed(b"\x1b]133;C\x1b\\\x1b[?2004h");
        assert!(!e.paste_presses_return(lines), "the program may take it");
        e.feed(b"\x1b]133;D;0\x1b\\\x1b]133;A;redraw=0\x1b\\$ ");
        assert!(e.paste_presses_return(lines), "bash 3.2 does not");

        e.feed(b"\x1b]133;C\x1b\\\x1b]133;D;0\x1b\\\x1b]133;A;redraw=0\x1b\\\x1b[?2004h$ ");
        assert!(!e.paste_presses_return(lines), "zsh at its prompt does");
    }
}
