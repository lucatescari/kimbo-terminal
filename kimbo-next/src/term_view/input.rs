//! Keyboard, paste and mouse input for a terminal pane.
//!
//! Keys: gpui's [`KeyDownEvent`] becomes Kimbo's [`KeyInput`]
//! ([`key_input_from`]) and the pane's engine encodes it, so the bytes
//! follow the program's modes, kitty keyboard flags included (kimbo-vt; the
//! alacritty adapter uses the legacy table). Key bindings run first: gpui
//! dispatches an action bound to the keystroke (⌘V paste, ⌘W, ⌘Q) before
//! any key-down listener. A key with ⌘ held is never sent to the program
//! (xterm would add the Super bit, and the kitty protocol would escape-code
//! it): it propagates to the bindings and to macOS. Typed and pasted bytes
//! go through [`TerminalView::send_input`], which scrolls a scrolled back
//! viewport to the bottom; input the pane refuses (see `Pane::write`)
//! plays the system bell. Key releases are not reported (no engine models
//! them yet). A key that only types its text (printable, no Control or
//! ⌘, Option not acting as Meta, and the engine encodes it as that text:
//! [`types_plain_text`]) is not sent by `key_down`: it propagates, gpui
//! hands it to the window's input context, and the text arrives through
//! the view's text input handler (`ime`), once. That is how a dead key
//! (`^`, then `e`) composes `ê`. Other keys are encoded from
//! `Keystroke::key_char` here, as are text keys while the program's kitty
//! keyboard flags escape-code them. gpui's macOS window gives a key to the
//! window's input context before `TerminalView::key_down` while text is
//! marked, for keys that type no text (arrows, Escape) and, with an input
//! method active, for printable keys; a key the input context does not
//! use comes back to `key_down` once (`doCommandBySelector:`). While text
//! is marked `key_down` sends nothing: Return and Escape then belong to the
//! input method (commit, cancel), never to the program. A key with ⌘ held
//! first ends the composition (`platform::end_composition_on_command_keys`)
//! so ⌘ shortcuts still run. Keypad keys are not told apart from the main
//! keys: gpui 0.3.0 reports no keypad flag, so application keypad mode
//! (DECKPAM) has no effect.
//!
//! Mouse: reports go to the program only when its mouse mode asks (the
//! engine decides), in the program's screen coordinates: while the
//! viewport is scrolled back, a press or motion over a history row is not
//! the program's and is dropped (a release of a reported press is still
//! sent, as one outside the grid is). Motion is reported only when it
//! enters another cell; the last reported cell is kept per view and
//! forgotten when the pointer leaves the grid or the program changes its
//! mouse mode. Shift held bypasses reporting (it forces the terminal's
//! own selection, see `selecting`); a release is reported only for a
//! press that was. Reports do not scroll the viewport. Without a mouse
//! mode, left and right presses are the selection's.
//!
//! Wheel: with a mouse mode the program gets wheel button presses, one per
//! line; on the alternate screen without one, arrow keys (alternate scroll,
//! mode 1007, on by default, as Ghostty does); otherwise, or with Shift
//! held, the viewport scrolls through history.

use gpui::{
    ClipboardEntry, ClipboardItem, Context, KeyDownEvent, Modifiers, MouseButton as GpuiButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollEvent, Window,
};

use super::TerminalView;
use crate::engine::keys::encode_paste_with;
use crate::engine::{
    KeyCode, KeyInput, KeyMods, MouseAction, MouseButton, MouseFormat, MouseInput, MouseTracking,
    OptionAsAlt,
};

/// Option types characters until the settings plan reads the choice from
/// the config, as Kimbo (xterm.js, `macOptionIsMeta` off) does today: on a
/// Swiss German layout Option+G is `@`.
/// Pick `Both` with [`TerminalView::set_option_as_alt`] for Option as Meta.
/// gpui 0.3.0 reports no left or right Option, so [`key_input_from`] treats
/// `Left` and `Right` as `Both` until it does.
pub const DEFAULT_OPTION_AS_ALT: OptionAsAlt = OptionAsAlt::None;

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
/// `option_as_alt` (`Left` and `Right` act as `Both`: gpui does not say
/// which Option is held). `None` for a key with ⌘ held (the app's and
/// macOS's, never the program's), a modifier key on its own, or a key
/// that is neither known nor types text.
pub fn key_input_from(event: &KeyDownEvent, option_as_alt: OptionAsAlt) -> Option<KeyInput> {
    let ks = &event.keystroke;
    if ks.modifiers.platform {
        return None;
    }
    let option_as_alt = match option_as_alt {
        OptionAsAlt::Left | OptionAsAlt::Right => OptionAsAlt::Both,
        other => other,
    };
    let mut mods = key_mods(&ks.modifiers);
    let mut typed = ks.key_char.clone().unwrap_or_default();
    if typed.is_empty() && mods.ctrl && ks.key.chars().count() == 1 {
        // macOS gives no text with Control held; the encoder makes the
        // control byte from the key's character (Ctrl+[ is ESC), as
        // Ghostty passes the characters ignoring Control.
        typed = ks.key.clone();
    }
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

/// Whether `input` only types its text: the engine encodes it as exactly
/// that text (no Control, no ⌘, Option not acting as Meta, no kitty
/// keyboard flag that escape-codes text keys), and the text is printable.
/// Such a key goes through the window's input context, so a dead key can
/// compose with the next one.
pub fn types_plain_text(input: &KeyInput, encoded: &[u8]) -> bool {
    !input.text.is_empty()
        && !input.mods.ctrl
        && !input.mods.cmd
        && input.text.chars().all(|c| !c.is_control())
        && encoded == input.text.as_bytes()
}

/// What the view remembers between mouse events.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct MouseState {
    /// The cell of the last report, in screen coordinates; motion within
    /// it is not reported.
    last_cell: Option<(u16, u16)>,
    /// The program's mouse mode at the last event; a change forgets
    /// `last_cell`.
    mode: Option<(MouseTracking, MouseFormat)>,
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
    /// key was sent; a key with ⌘ held and a key that only types text (it
    /// reaches the program through the input context) are left to
    /// propagate, and a key pressed while text is marked is not sent.
    pub(crate) fn key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Any key but a modifier on its own takes the image preview away.
        if !event.keystroke.is_modifier_key() {
            self.preview_dismiss(cx);
        }
        if event.keystroke.modifiers.platform {
            return;
        }
        if self.marked_text().is_some() {
            // The composition's key, handed back by the input context: not
            // the program's (see the module docs).
            return;
        }
        let Some(input) = key_input_from(event, self.option_as_alt) else {
            return;
        };
        let mut out = Vec::new();
        let wrote = self.pane.engine().encode_key(&input, &mut out);
        if wrote {
            // A key the program gets (typed text included): the mascot
            // wakes and counts it.
            crate::mascot::emit(cx, crate::mascot::KimboEvent::Typed);
        }
        if wrote && types_plain_text(&input, &out) {
            // Left to propagate: gpui hands it to the input context, which
            // types it (`insertText:`, sent by `ime`) or starts a dead key
            // (`setMarkedText:`).
            return;
        }
        if wrote {
            if !self.send_input(&out, cx) {
                window.play_system_bell();
            }
            cx.stop_propagation();
        }
    }

    /// Pastes `text`, bracketed when the program asked for it. Returns
    /// `false` when the pane refused it (see `Pane::write`). The empty
    /// text still sends the bracketed paste markers, as xterm.js does:
    /// Claude Code reads an empty bracketed paste as "attach the
    /// clipboard's image". Unbracketed it sends nothing.
    pub fn paste(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        let mut out = Vec::new();
        self.pane.engine().encode_paste(text, &mut out);
        self.send_input(&out, cx)
    }

    /// How many Paste actions reached this view, for tests.
    pub fn paste_dispatches(&self) -> usize {
        self.paste_dispatches
    }

    /// Pastes the clipboard (⌘V, Edit > Paste): the text
    /// [`clipboard_paste_text`] reads from it. A refused paste plays the
    /// system bell (the pane also logs it once).
    pub(crate) fn paste_clipboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.paste_dispatches += 1;
        let text = clipboard_paste_text(cx.read_from_clipboard().as_ref());
        if !self.paste(&text, cx) {
            window.play_system_bell();
        }
    }

    /// Forgets the motion dedup cell when the program changed its mouse
    /// mode since the last event, and clears the selection when it turned
    /// mouse tracking on. Returns whether the program tracks the mouse.
    fn follow_mouse_mode(&mut self) -> bool {
        let mode = self.pane.engine().mouse_mode();
        if self.mouse.mode != Some(mode) {
            self.mouse.mode = Some(mode);
            self.mouse.last_cell = None;
        }
        self.follow_tracking(mode.0)
    }

    /// The report for a mouse event at window position `at`, and the
    /// program's screen cell it falls in (clamped to the grid). `None`
    /// before the first frame, and for a press or motion over a history row
    /// of a scrolled back viewport (not the program's screen).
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
        let view_y = f32::from(at.y - origin.y) / ch;
        // Screen row `r` of the program is drawn `drawn_offset` rows down.
        let fy = view_y - self.drawn_offset as f32;
        if action != MouseAction::Release && view_y >= 0.0 && fy < 0.0 {
            return None;
        }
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

    /// A button pressed over the grid. Returns whether it was taken:
    /// reported to the program, or a selection press (see `selecting`).
    pub(crate) fn mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        window.focus(&self.focus_handle, cx);
        if self.link_press(event) {
            // ⌘ on a hovered link: the link's, never a selection or a
            // report.
            return true;
        }
        let Some((i, button)) = button_index(event.button) else {
            return false;
        };
        let tracks = self.follow_mouse_mode();
        if !tracks || event.modifiers.shift {
            // The terminal's own press: Shift forces a selection in a
            // program that tracks the mouse, and is never reported.
            let taken = self.selection_press(event, tracks, cx);
            if taken && event.button == GpuiButton::Right {
                // The word under the pointer is selected (or the
                // selection it is in kept): the window opens the context
                // menu there.
                cx.emit(super::TerminalEvent::ContextMenu(event.position));
            }
            return taken;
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

    /// A button released anywhere: ends a selection drag; reported only if
    /// its press was.
    pub(crate) fn mouse_up(&mut self, event: &MouseUpEvent, cx: &mut Context<Self>) -> bool {
        if self.link_release(event, cx) {
            return true;
        }
        self.selection_release(event, cx);
        let Some((i, button)) = button_index(event.button) else {
            return false;
        };
        if !std::mem::take(&mut self.mouse.held[i]) {
            return false;
        }
        self.follow_mouse_mode();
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

    /// The mouse moved; `inside` tells whether it is over the grid. A
    /// selection drag takes it; otherwise reported once per cell, and
    /// outside the grid only in a drag.
    pub(crate) fn mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        inside: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        self.preview_pointer(event.position);
        let held = self.link_motion(event, inside, cx);
        self.preview_follow(cx);
        if held {
            return false;
        }
        if self.selection_motion(event, cx) {
            return false;
        }
        if event.modifiers.shift {
            return false;
        }
        let button = event
            .pressed_button
            .and_then(button_index)
            .filter(|(i, _)| self.mouse.held[*i])
            .map(|(i, _)| HELD_BUTTONS[i]);
        if !inside && button.is_none() {
            // Left the grid: coming back into the same cell is new motion.
            self.mouse.last_cell = None;
            return false;
        }
        self.follow_mouse_mode();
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

/// The text ⌘V pastes from the clipboard `item`: what today's app reads,
/// the `text/plain` of WebKit's paste event (xterm.js
/// `handlePasteEvent`). That is the clipboard's plain text flavour, and
/// the empty text when it has none: an image only, rich text only, or an
/// empty clipboard. While Finder's copied files are on it WebKit hides
/// `text/plain` (so a page never learns a path), so files paste the empty
/// text too, neither the names Finder writes as text nor the paths
/// (gpui's own `ClipboardItem::text` would give either).
pub fn clipboard_paste_text(item: Option<&ClipboardItem>) -> String {
    let Some(item) = item else {
        return String::new();
    };
    let entries = item.entries();
    if entries
        .iter()
        .any(|e| matches!(e, ClipboardEntry::ExternalPaths(_)))
    {
        return String::new();
    }
    entries
        .iter()
        .filter_map(|e| match e {
            ClipboardEntry::String(s) => Some(s.text().as_str()),
            _ => None,
        })
        .collect()
}

/// The bytes ⌘V sends for the clipboard `item` to a program with
/// bracketed paste (mode 2004) on or off: the paste encoding every engine
/// shares, of [`clipboard_paste_text`].
pub fn clipboard_paste_bytes(item: Option<&ClipboardItem>, bracketed: bool) -> Vec<u8> {
    let mut out = Vec::new();
    encode_paste_with(&clipboard_paste_text(item), bracketed, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use gpui::{ClipboardEntry, ClipboardItem, ExternalPaths, Image, ImageFormat};

    use super::clipboard_paste_bytes;

    const START: &[u8] = b"\x1b[200~";
    const END: &[u8] = b"\x1b[201~";

    fn image() -> ClipboardEntry {
        ClipboardEntry::Image(Image::from_bytes(
            ImageFormat::Png,
            b"\x89PNG\r\n\x1a\n".to_vec(),
        ))
    }

    fn text(s: &str) -> ClipboardEntry {
        ClipboardEntry::String(gpui::ClipboardString::new(s.into()))
    }

    /// What gpui reads for Finder's copied files: the paths, then the
    /// file names Finder also writes as plain text.
    fn finder_files() -> Vec<ClipboardEntry> {
        vec![
            ClipboardEntry::ExternalPaths(ExternalPaths(
                vec![
                    PathBuf::from("/Users/me/Desktop/shot one.png"),
                    PathBuf::from("/Users/me/notes.txt"),
                ]
                .into(),
            )),
            text("shot one.png\rnotes.txt"),
        ]
    }

    fn item(entries: Vec<ClipboardEntry>) -> ClipboardItem {
        ClipboardItem { entries }
    }

    fn bracketed(inner: &[u8]) -> Vec<u8> {
        [START, inner, END].concat()
    }

    /// The owner's report: an image on the clipboard, ⌘V into Claude
    /// Code. Today's app (xterm.js) pastes the empty `text/plain` and
    /// still writes the bracketed paste markers, which Claude Code reads
    /// as "attach the clipboard's image".
    #[test]
    fn image_only_clipboard_sends_the_empty_bracketed_pair() {
        let image_only = item(vec![image()]);
        assert_eq!(
            clipboard_paste_bytes(Some(&image_only), true),
            bracketed(b"")
        );
    }

    /// Without mode 2004 xterm.js pastes the empty text: no byte at all.
    #[test]
    fn image_only_clipboard_sends_nothing_without_bracketed_paste() {
        let image_only = item(vec![image()]);
        assert_eq!(clipboard_paste_bytes(Some(&image_only), false), b"");
    }

    /// An empty clipboard and an empty string read as the empty text too.
    #[test]
    fn empty_clipboard_and_empty_text_paste_the_empty_text() {
        let empty = item(vec![text("")]);
        for clip in [None, Some(&empty)] {
            assert_eq!(clipboard_paste_bytes(clip, true), bracketed(b""));
            assert_eq!(clipboard_paste_bytes(clip, false), b"");
        }
    }

    #[test]
    fn text_pastes_as_before() {
        let clip = item(vec![text("echo hi")]);
        assert_eq!(
            clipboard_paste_bytes(Some(&clip), true),
            bracketed(b"echo hi")
        );
        assert_eq!(clipboard_paste_bytes(Some(&clip), false), b"echo hi");
    }

    /// An image with a plain text flavour (a browser's image with its
    /// URL, an app that writes both) pastes the text, as `text/plain`
    /// holds it.
    #[test]
    fn image_with_text_pastes_the_text() {
        let both = item(vec![text("caption"), image()]);
        assert_eq!(
            clipboard_paste_bytes(Some(&both), true),
            bracketed(b"caption")
        );
        assert_eq!(clipboard_paste_bytes(Some(&both), false), b"caption");
    }

    /// Finder's copied files: WebKit hides `text/plain` while files are
    /// on the clipboard (so a page never learns a path), so today's app
    /// pastes the empty text: neither the names nor the paths.
    #[test]
    fn finder_files_paste_the_empty_text() {
        let files = item(finder_files());
        assert_eq!(clipboard_paste_bytes(Some(&files), true), bracketed(b""));
        assert_eq!(clipboard_paste_bytes(Some(&files), false), b"");
        let paths_only = item(finder_files()[..1].to_vec());
        assert_eq!(
            clipboard_paste_bytes(Some(&paths_only), true),
            bracketed(b"")
        );
        assert_eq!(clipboard_paste_bytes(Some(&paths_only), false), b"");
    }
}
