//! Keyboard, paste and mouse input for a terminal pane.
//!
//! Keys: gpui's [`KeyDownEvent`] becomes Kimbo's [`KeyInput`]
//! ([`key_input_from`]) and the pane's engine encodes it, so the bytes
//! follow the program's modes, kitty keyboard flags included (kimbo-vt; the
//! alacritty adapter uses the legacy table). Key bindings run first: gpui
//! dispatches an action bound to the keystroke (⌘V paste, ⌘W, ⌘Q) before
//! any key-down listener, and a key the engine encodes to nothing (a ⌘
//! combination with no binding) is left to propagate. Typed and pasted
//! bytes go through [`TerminalView::send_input`], which scrolls a scrolled
//! back viewport to the bottom. Key releases are not reported (no engine
//! models them yet). IME and dead keys are spike 1d: text comes from
//! `Keystroke::key_char`.
//!
//! Mouse: reports go to the program only when its mouse mode asks (the
//! engine decides). Motion is reported only when it enters another cell,
//! the last reported cell being kept per view. Shift held bypasses
//! reporting (it is for the terminal's own selection, a later task); a
//! release is reported only for a press that was. Reports do not scroll
//! the viewport.
//!
//! Wheel: with a mouse mode the program gets wheel button presses, one per
//! line; on the alternate screen without one, arrow keys (alternate scroll,
//! mode 1007, on by default, as Ghostty does); otherwise, or with Shift
//! held, the viewport scrolls through history.

use gpui::{
    Context, KeyDownEvent, Modifiers, MouseButton as GpuiButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, Point, ScrollEvent, Window,
};

use super::TerminalView;
use crate::engine::{
    KeyCode, KeyInput, KeyMods, MouseAction, MouseButton, MouseInput, OptionAsAlt,
};

/// Option as Meta until the settings plan reads it from the config: both
/// Option keys act as Alt. gpui reports no left or right Option, so
/// `Left` and `Right` treat every Option as the left one.
pub const DEFAULT_OPTION_AS_ALT: OptionAsAlt = OptionAsAlt::Both;

/// The most wheel reports or arrow keys one wheel event sends.
pub const MAX_WHEEL_STEPS: usize = 32;

/// The character Shift types on a US layout key, for a keystroke that
/// still holds Shift on an unshifted symbol (`shift-1`). macOS never
/// reports one: gpui resolves the shifted character through the layout
/// there (`!`, with Shift used up), and this table is not consulted.
fn us_shifted(c: char) -> Option<char> {
    Some(match c {
        '1' => '!',
        '2' => '@',
        '3' => '#',
        '4' => '$',
        '5' => '%',
        '6' => '^',
        '7' => '&',
        '8' => '*',
        '9' => '(',
        '0' => ')',
        '-' => '_',
        '=' => '+',
        '[' => '{',
        ']' => '}',
        '\\' => '|',
        ';' => ':',
        '\'' => '"',
        ',' => '<',
        '.' => '>',
        '/' => '?',
        '`' => '~',
        _ => return None,
    })
}

fn named_key(key: &str) -> Option<KeyCode> {
    Some(match key {
        "enter" => KeyCode::Enter,
        "tab" => KeyCode::Tab,
        "backspace" => KeyCode::Backspace,
        "escape" => KeyCode::Escape,
        "delete" => KeyCode::Delete,
        "insert" => KeyCode::Insert,
        "home" => KeyCode::Home,
        "end" => KeyCode::End,
        "pageup" => KeyCode::PageUp,
        "pagedown" => KeyCode::PageDown,
        "up" => KeyCode::ArrowUp,
        "down" => KeyCode::ArrowDown,
        "left" => KeyCode::ArrowLeft,
        "right" => KeyCode::ArrowRight,
        _ => {
            let n: u8 = key.strip_prefix('f')?.parse().ok()?;
            return (1..=24).contains(&n).then_some(KeyCode::F(n));
        }
    })
}

/// Kimbo's modifier set for gpui's. gpui has no left or right Option.
pub fn key_mods(m: &Modifiers) -> KeyMods {
    KeyMods {
        shift: m.shift,
        ctrl: m.control,
        alt: m.alt,
        cmd: m.platform,
        right_alt: false,
    }
}

/// The key press `event` describes, with Option as Meta set to
/// `option_as_alt`. `None` for a modifier key on its own, or a key that is
/// neither known nor types text.
pub fn key_input_from(event: &KeyDownEvent, option_as_alt: OptionAsAlt) -> Option<KeyInput> {
    let ks = &event.keystroke;
    let mut mods = key_mods(&ks.modifiers);
    let typed = ks.key_char.clone().unwrap_or_default();
    let (key, text) = if ks.key == "space" {
        (Some(KeyCode::Char(' ')), typed)
    } else if let Some(code) = named_key(&ks.key) {
        // Named keys carry no text (macOS gives Enter as "\n").
        (Some(code), String::new())
    } else {
        let mut chars = ks.key.chars();
        match (chars.next(), chars.next()) {
            (Some(c), None) => {
                match us_shifted(c).filter(|_| mods.shift) {
                    // Shift still held on an unshifted symbol: the shifted
                    // character, Shift used up, as macOS reports it.
                    Some(shifted) => {
                        mods.shift = false;
                        let text = if typed.is_empty() || typed == ks.key {
                            shifted.to_string()
                        } else {
                            typed
                        };
                        (Some(KeyCode::Char(shifted)), text)
                    }
                    None => (Some(KeyCode::Char(c)), typed),
                }
            }
            // A key with a longer name: only its text, if it typed any.
            _ if !typed.is_empty() && !ks.is_modifier_key() => (None, typed),
            _ => return None,
        }
    };
    Some(KeyInput {
        key,
        text,
        mods,
        option_as_alt,
        repeat: event.is_held,
    })
}

/// What the view remembers between mouse events.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct MouseState {
    /// The cell of the last report; motion within it is not reported.
    last_cell: Option<(u16, u16)>,
    /// Left, middle, right: a press of it was reported and not released.
    held: [bool; 3],
}

fn button_index(button: GpuiButton) -> Option<(usize, MouseButton)> {
    match button {
        GpuiButton::Left => Some((0, MouseButton::Left)),
        GpuiButton::Middle => Some((1, MouseButton::Middle)),
        GpuiButton::Right => Some((2, MouseButton::Right)),
        _ => None,
    }
}

const HELD_BUTTONS: [MouseButton; 3] = [MouseButton::Left, MouseButton::Middle, MouseButton::Right];

impl TerminalView {
    /// Option as Meta for this pane's keys.
    pub fn set_option_as_alt(&mut self, option_as_alt: OptionAsAlt) {
        self.option_as_alt = option_as_alt;
    }

    pub fn option_as_alt(&self) -> OptionAsAlt {
        self.option_as_alt
    }

    /// A key press while the pane has focus. Stops propagation once the
    /// key was sent.
    pub(crate) fn key_down(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let Some(input) = key_input_from(event, self.option_as_alt) else {
            return;
        };
        let mut out = Vec::new();
        let wrote = self.pane.engine().encode_key(&input, &mut out);
        if wrote {
            self.send_input(&out, cx);
            cx.stop_propagation();
        }
    }

    /// Pastes `text`, bracketed when the program asked for it.
    pub fn paste(&mut self, text: &str, cx: &mut Context<Self>) {
        if text.is_empty() {
            return;
        }
        let mut out = Vec::new();
        self.pane.engine().encode_paste(text, &mut out);
        self.send_input(&out, cx);
    }

    /// Pastes the clipboard's text (⌘V).
    pub(crate) fn paste_clipboard(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.paste(&text, cx);
        }
    }

    /// The report for a mouse event at window position `at`, and the cell
    /// it falls in (clamped to the grid). `None` before the first frame.
    fn mouse_input(
        &self,
        action: MouseAction,
        button: Option<MouseButton>,
        modifiers: &Modifiers,
        at: Point<Pixels>,
    ) -> Option<(MouseInput, (u16, u16))> {
        let origin = self.grid_origin?;
        let cell = self.cell_size();
        let (cw, ch) = (f32::from(cell.width), f32::from(cell.height));
        if cw <= 0.0 || ch <= 0.0 {
            return None;
        }
        // In cells, from the grid's top left; outside the grid in a drag.
        let fx = f32::from(at.x - origin.x) / cw;
        let fy = f32::from(at.y - origin.y) / ch;
        let (cols, rows) = self.grid;
        let clamp = |f: f32, n: u16| f.floor().clamp(0.0, f32::from(n.max(1) - 1)) as u16;
        // The engine maps pixels to cells with its whole-pixel cell size;
        // scaling by it keeps the cell the view computed.
        let (pw, ph) = self.metrics.cell_px();
        let input = MouseInput {
            action,
            button,
            mods: key_mods(modifiers),
            x: fx * f32::from(pw),
            y: fy * f32::from(ph),
            any_button_pressed: self.mouse.held.iter().any(|h| *h),
        };
        Some((input, (clamp(fx, cols), clamp(fy, rows))))
    }

    /// Encodes `input` and sends it to the program if its mouse mode asks
    /// for it; the reported cell becomes the last one. Reports never
    /// scroll the viewport.
    fn report(&mut self, input: &MouseInput, cell: (u16, u16)) -> bool {
        let mut out = Vec::new();
        if !self.pane.engine().encode_mouse(input, &mut out) {
            return false;
        }
        self.mouse.last_cell = Some(cell);
        self.pane.write(&out);
        true
    }

    /// A button pressed over the grid. Returns whether it was reported.
    pub(crate) fn mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        window.focus(&self.focus_handle, cx);
        let Some((i, button)) = button_index(event.button) else {
            return false;
        };
        if event.modifiers.shift {
            return false;
        }
        self.mouse.held[i] = true;
        let Some((input, cell)) = self.mouse_input(
            MouseAction::Press,
            Some(button),
            &event.modifiers,
            event.position,
        ) else {
            self.mouse.held[i] = false;
            return false;
        };
        let reported = self.report(&input, cell);
        self.mouse.held[i] = reported;
        reported
    }

    /// A button released anywhere: reported only if its press was.
    pub(crate) fn mouse_up(&mut self, event: &MouseUpEvent) -> bool {
        let Some((i, button)) = button_index(event.button) else {
            return false;
        };
        if !std::mem::take(&mut self.mouse.held[i]) {
            return false;
        }
        let Some((input, cell)) = self.mouse_input(
            MouseAction::Release,
            Some(button),
            &event.modifiers,
            event.position,
        ) else {
            return false;
        };
        self.report(&input, cell)
    }

    /// The mouse moved; `inside` tells whether it is over the grid.
    /// Reported once per cell, and outside the grid only in a drag.
    pub(crate) fn mouse_move(&mut self, event: &MouseMoveEvent, inside: bool) -> bool {
        if event.modifiers.shift {
            return false;
        }
        let button = event
            .pressed_button
            .and_then(button_index)
            .filter(|(i, _)| self.mouse.held[*i])
            .map(|(i, _)| HELD_BUTTONS[i]);
        if !inside && button.is_none() {
            return false;
        }
        let Some((input, cell)) = self.mouse_input(
            MouseAction::Motion,
            button,
            &event.modifiers,
            event.position,
        ) else {
            return false;
        };
        if self.mouse.last_cell == Some(cell) {
            return false;
        }
        self.report(&input, cell)
    }

    /// One wheel or trackpad event over the grid. Returns whether the
    /// viewport moved (the caller redraws).
    pub(crate) fn wheel(&mut self, event: &ScrollEvent) -> bool {
        let rows = self.wheel_rows(event.delta);
        if rows == 0 {
            return false;
        }
        if !event.modifiers.shift {
            let steps = rows.unsigned_abs().min(MAX_WHEEL_STEPS);
            let (button, arrow) = if rows > 0 {
                (MouseButton::WheelUp, KeyCode::ArrowUp)
            } else {
                (MouseButton::WheelDown, KeyCode::ArrowDown)
            };
            let mut one = Vec::new();
            {
                let engine = self.pane.engine();
                let reported = self
                    .mouse_input(
                        MouseAction::Press,
                        Some(button),
                        &event.modifiers,
                        event.position,
                    )
                    .is_some_and(|(input, _)| engine.encode_mouse(&input, &mut one));
                if !reported && engine.alternate_scroll() {
                    let key = KeyInput::new(arrow, "", KeyMods::default())
                        .with_option_as_alt(self.option_as_alt);
                    engine.encode_key(&key, &mut one);
                }
            }
            if !one.is_empty() {
                self.pane.write(&one.repeat(steps));
                return false;
            }
        }
        let before = self.offset;
        self.scroll_lines(rows);
        self.offset != before
    }
}
