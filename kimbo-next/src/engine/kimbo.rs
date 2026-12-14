//! [`KimboVtEngine`]: Kimbo's own engine, `crates/kimbo-vt`, behind the
//! [`TerminalEngine`] trait.

use kimbo_vt::input::{
    encode_mouse, encode_paste, Mods, MouseAction as VtMouseAction, MouseButton as VtMouseButton,
    MouseEvent, MouseOptions, MouseSize,
};
use kimbo_vt::{clipboard_reply, ClipboardTarget, ColorScheme, Config, CursorStyle, Damage, Event};

use super::keys::encode_key_with;
use super::{
    ClipboardKind, CursorShape, EngineCaps, EngineColors, EngineCursor, EngineDamage, EngineEvent,
    KeyInput, MouseAction, MouseButton, MouseInput, RenderRow, TerminalEngine,
};

/// The cell size in pixels until the app passes the real one with
/// [`TerminalEngine::resize`]: a 13 pt monospace cell at 1x, close enough
/// that a size report before the first resize is not absurd.
pub const DEFAULT_CELL_PX: (u16, u16) = (8, 16);

/// kimbo-vt as a [`TerminalEngine`].
///
/// It does the engine duties of the stage 1 report itself: default colours,
/// cell pixel size and colour scheme are set in [`KimboVtEngine::new`] and
/// on every [`TerminalEngine::set_theme_colors`], and every call that can
/// make the terminal reply or raise events moves those into this engine's
/// own buffers at once.
pub struct KimboVtEngine {
    term: kimbo_vt::Terminal,
    cell_px: (u16, u16),
    pty_out: Vec<u8>,
    events: Vec<EngineEvent>,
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
        };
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
        self.term.feed(bytes);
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

    fn encode_key(&self, key: &KeyInput, out: &mut Vec<u8>) -> bool {
        encode_key_with(key, self.term.key_options(), out)
    }

    fn encode_paste(&self, text: &str, out: &mut Vec<u8>) {
        encode_paste(text.as_bytes(), self.term.paste_options(), out);
    }

    fn encode_mouse(&self, ev: &MouseInput, out: &mut Vec<u8>) -> bool {
        let start = out.len();
        let (cols, rows) = self.term.size();
        let (cw, ch) = (u32::from(self.cell_px.0), u32::from(self.cell_px.1));
        let opts = MouseOptions {
            tracking: self.term.mouse_tracking(),
            format: self.term.mouse_format(),
            size: MouseSize {
                screen_width: u32::from(cols) * cw,
                screen_height: u32::from(rows) * ch,
                cell_width: cw,
                cell_height: ch,
                ..MouseSize::default()
            },
            any_button_pressed: ev.any_button_pressed,
        };
        let mut mods = Mods::empty();
        mods.set(Mods::SHIFT, ev.mods.shift);
        mods.set(Mods::CTRL, ev.mods.ctrl);
        mods.set(Mods::ALT, ev.mods.alt);
        mods.set(Mods::SUPER, ev.mods.cmd);
        let event = MouseEvent {
            action: match ev.action {
                MouseAction::Press => VtMouseAction::Press,
                MouseAction::Release => VtMouseAction::Release,
                MouseAction::Motion => VtMouseAction::Motion,
            },
            button: ev.button.map(|b| match b {
                MouseButton::Left => VtMouseButton::Left,
                MouseButton::Middle => VtMouseButton::Middle,
                MouseButton::Right => VtMouseButton::Right,
                MouseButton::WheelUp => VtMouseButton::Four,
                MouseButton::WheelDown => VtMouseButton::Five,
                MouseButton::WheelLeft => VtMouseButton::Six,
                MouseButton::WheelRight => VtMouseButton::Seven,
            }),
            mods,
            x: ev.x,
            y: ev.y,
        };
        // The view keeps the last reported cell (motion deduplication).
        encode_mouse(&event, &opts, None, out);
        out.len() > start
    }

    fn set_theme_colors(&mut self, colors: &EngineColors) {
        self.term.set_default_foreground(Some(colors.foreground));
        self.term.set_default_background(Some(colors.background));
        self.term.set_default_cursor_color(Some(colors.cursor));
        let mut palette = *self.term.palette().defaults();
        palette[..16].copy_from_slice(&colors.ansi);
        self.term.set_default_palette(palette);
        self.term
            .set_cell_pixel_size(self.cell_px.0, self.cell_px.1);
        self.term.set_color_scheme(if colors.dark {
            ColorScheme::Dark
        } else {
            ColorScheme::Light
        });
        self.drain_terminal();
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
}
