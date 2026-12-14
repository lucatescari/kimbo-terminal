// Ported from Ghostty (MIT), src/input/mouse_encode.zig, src/input/mouse.zig,
// src/terminal/mouse.zig and the coordinate conversion of
// src/renderer/size.zig at vt-1.0.2.

//! Mouse reports: which events a tracking mode reports and how a format
//! writes them.

use super::key::Mods;
use super::{push_decimal, push_signed};

/// The mouse tracking mode a program set, the last of modes 9, 1000, 1002
/// and 1003 (Ghostty's `MouseEvent`). Resetting any of them turns tracking
/// off; the modes alone cannot say which is in effect, so the terminal
/// keeps this separately ([`crate::Terminal::mouse_tracking`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum MouseTracking {
    #[default]
    None,
    /// Mode 9: presses of the left, middle and right buttons, no
    /// modifiers.
    X10,
    /// Mode 1000: presses and releases.
    Normal,
    /// Mode 1002: presses, releases and motion with a button held.
    Button,
    /// Mode 1003: everything, motion without a button too.
    Any,
}

/// The report format, the last of modes 1005, 1006, 1015 and 1016 set;
/// resetting any of them returns to X10.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum MouseFormat {
    /// `CSI M` and three bytes; coordinates up to 223.
    #[default]
    X10,
    /// Mode 1005: `CSI M` with UTF-8 encoded values.
    Utf8,
    /// Mode 1006: `CSI < b ; x ; y M` (`m` for a release).
    Sgr,
    /// Mode 1015: `CSI b ; x ; y M`.
    Urxvt,
    /// Mode 1016: SGR with pixel coordinates.
    SgrPixels,
}

/// What the mouse did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum MouseAction {
    #[default]
    Press,
    Release,
    Motion,
}

/// A mouse button. Four to seven are the scroll wheel (up, down, left,
/// right); ten and eleven cannot be reported.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MouseButton {
    Unknown,
    Left,
    Right,
    Middle,
    Four,
    Five,
    Six,
    Seven,
    Eight,
    Nine,
    Ten,
    Eleven,
}

/// A mouse event. The position is in pixels of the terminal view, padding
/// included, (0, 0) at its top left; it may lie outside the view.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MouseEvent {
    pub action: MouseAction,
    /// The button pressed or released, or the one held during motion;
    /// `None` for motion with no button held.
    pub button: Option<MouseButton>,
    pub mods: Mods,
    pub x: f32,
    pub y: f32,
}

/// The view's geometry in pixels, to turn a position into a cell (Ghostty's
/// renderer `Size`). The grid is what fits in the view minus the padding.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct MouseSize {
    pub screen_width: u32,
    pub screen_height: u32,
    /// The cell size; zero counts as one.
    pub cell_width: u32,
    pub cell_height: u32,
    pub padding_top: u32,
    pub padding_bottom: u32,
    pub padding_left: u32,
    pub padding_right: u32,
}

/// A cell of the view, zero-based.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct CellPos {
    pub x: u16,
    pub y: u16,
}

/// The state that decides how mouse events are reported.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MouseOptions {
    pub tracking: MouseTracking,
    pub format: MouseFormat,
    pub size: MouseSize,
    /// A button is held (counting the event's own press). Motion outside
    /// the view is reported only while one is, so a program sees a drag
    /// that leaves the window.
    pub any_button_pressed: bool,
}

/// Whether Shift with a click goes to the program (with tracking on) or
/// selects text (Ghostty's `mouse-shift-capture`). The program may ask with
/// XTSHIFTESCAPE (`CSI > 1 s` / `CSI > 0 s`,
/// [`crate::Terminal::mouse_shift_capture`]); `Never` and `Always` override
/// it, `False` and `True` are the default when it did not ask.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum MouseShiftCapture {
    Never,
    #[default]
    False,
    True,
    Always,
}

impl MouseShiftCapture {
    /// Whether a Shift-click is the program's, given what the program
    /// asked for (Ghostty's `Surface.mouseShiftCapture`).
    pub fn captures(self, requested: Option<bool>) -> bool {
        match self {
            MouseShiftCapture::Never => false,
            MouseShiftCapture::Always => true,
            MouseShiftCapture::False => requested.unwrap_or(false),
            MouseShiftCapture::True => requested.unwrap_or(true),
        }
    }
}

/// Append the report for `event` to `out`, if the tracking mode reports it.
///
/// `last_cell` is the motion deduplication state: with it, motion within
/// the cell last reported sends nothing (except in the pixel format). The
/// app keeps one per pane and forgets it (sets it to `None`) when the size,
/// the tracking mode or the format changes.
pub fn encode_mouse(
    event: &MouseEvent,
    opts: &MouseOptions,
    last_cell: Option<&mut Option<CellPos>>,
    out: &mut Vec<u8>,
) {
    if !should_report(event, opts.tracking) {
        return;
    }

    // Outside the view only a drag is reported: motion tracking with a
    // button held. A release is always reported.
    if event.action != MouseAction::Release && out_of_viewport(event, &opts.size) {
        if !matches!(opts.tracking, MouseTracking::Button | MouseTracking::Any) {
            return;
        }
        if !opts.any_button_pressed {
            return;
        }
    }

    let cell = pos_to_cell(event, &opts.size);

    // Motion within the cell last reported says nothing new, except to a
    // program that asked for pixels.
    if let Some(last) = last_cell {
        if event.action == MouseAction::Motion
            && opts.format != MouseFormat::SgrPixels
            && *last == Some(cell)
        {
            return;
        }
        *last = Some(cell);
    }

    let Some(code) = button_code(event, opts) else {
        return;
    };
    let final_byte = if event.action == MouseAction::Release {
        b'm'
    } else {
        b'M'
    };
    match opts.format {
        MouseFormat::X10 => {
            // One byte each: 223 is the largest coordinate that fits.
            if cell.x > 222 || cell.y > 222 {
                return;
            }
            // Both bounds keep these in a byte.
            out.extend_from_slice(b"\x1b[M");
            out.push(32 + code);
            out.push(33 + cell.x as u8);
            out.push(33 + cell.y as u8);
        }
        MouseFormat::Utf8 => {
            out.extend_from_slice(b"\x1b[M");
            for v in [
                32 + u32::from(code),
                u32::from(cell.x) + 33,
                u32::from(cell.y) + 33,
            ] {
                // A column in the surrogate range (past 55000 cells) has
                // no encoding; Ghostty asserts it never happens.
                let c = char::from_u32(v).unwrap_or(char::REPLACEMENT_CHARACTER);
                let mut buf = [0u8; 4];
                out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            }
        }
        MouseFormat::Sgr => {
            out.extend_from_slice(b"\x1b[<");
            push_decimal(out, u32::from(code));
            out.push(b';');
            push_decimal(out, u32::from(cell.x) + 1);
            out.push(b';');
            push_decimal(out, u32::from(cell.y) + 1);
            out.push(final_byte);
        }
        MouseFormat::Urxvt => {
            out.extend_from_slice(b"\x1b[");
            push_decimal(out, 32 + u32::from(code));
            out.push(b';');
            push_decimal(out, u32::from(cell.x) + 1);
            out.push(b';');
            push_decimal(out, u32::from(cell.y) + 1);
            out.push(b'M');
        }
        MouseFormat::SgrPixels => {
            // Pixels from the grid's top left, unclamped: they may be
            // negative or past the grid.
            let x = (f64::from(event.x) - f64::from(opts.size.padding_left)).round();
            let y = (f64::from(event.y) - f64::from(opts.size.padding_top)).round();
            out.extend_from_slice(b"\x1b[<");
            push_decimal(out, u32::from(code));
            out.push(b';');
            push_signed(out, x as i32);
            out.push(b';');
            push_signed(out, y as i32);
            out.push(final_byte);
        }
    }
}

/// Whether the tracking mode reports this event at all (Ghostty's
/// `shouldReport`).
pub(super) fn should_report(event: &MouseEvent, tracking: MouseTracking) -> bool {
    match tracking {
        MouseTracking::None => false,
        MouseTracking::X10 => {
            event.action == MouseAction::Press
                && matches!(
                    event.button,
                    Some(MouseButton::Left | MouseButton::Middle | MouseButton::Right)
                )
        }
        MouseTracking::Normal => event.action != MouseAction::Motion,
        MouseTracking::Button => event.button.is_some(),
        MouseTracking::Any => true,
    }
}

/// The button number with the modifier and motion bits, or `None` for a
/// button no format can carry.
fn button_code(event: &MouseEvent, opts: &MouseOptions) -> Option<u8> {
    let mut code = match event.button {
        None => 3,
        // Only the SGR formats tell which button was released.
        Some(_)
            if event.action == MouseAction::Release
                && !matches!(opts.format, MouseFormat::Sgr | MouseFormat::SgrPixels) =>
        {
            3
        }
        Some(b) => match b {
            MouseButton::Left => 0,
            MouseButton::Middle => 1,
            MouseButton::Right => 2,
            MouseButton::Four => 64,
            MouseButton::Five => 65,
            MouseButton::Six => 66,
            MouseButton::Seven => 67,
            MouseButton::Eight => 128,
            MouseButton::Nine => 129,
            MouseButton::Unknown | MouseButton::Ten | MouseButton::Eleven => return None,
        },
    };
    // X10 tracking reports no modifiers.
    if opts.tracking != MouseTracking::X10 {
        if event.mods.contains(Mods::SHIFT) {
            code += 4;
        }
        if event.mods.contains(Mods::ALT) {
            code += 8;
        }
        if event.mods.contains(Mods::CTRL) {
            code += 16;
        }
    }
    if event.action == MouseAction::Motion {
        code += 32;
    }
    Some(code)
}

fn out_of_viewport(event: &MouseEvent, size: &MouseSize) -> bool {
    event.x < 0.0
        || event.y < 0.0
        || event.x > size.screen_width as f32
        || event.y > size.screen_height as f32
}

/// The cell under the position, clamped to the grid (Ghostty's renderer
/// coordinate conversion from surface to grid).
fn pos_to_cell(event: &MouseEvent, size: &MouseSize) -> CellPos {
    let cell_w = size.cell_width.max(1);
    let cell_h = size.cell_height.max(1);
    // The grid: what fits in the view minus the padding, at least 1x1.
    let grid = |screen: u32, pad_a: u32, pad_b: u32, cell: u32| -> u16 {
        let avail = screen.saturating_sub(pad_a.saturating_add(pad_b));
        // Ghostty divides in f32; the cast saturates.
        ((avail as f32 / cell as f32) as u16).max(1)
    };
    let cols = grid(
        size.screen_width,
        size.padding_left,
        size.padding_right,
        cell_w,
    );
    let rows = grid(
        size.screen_height,
        size.padding_top,
        size.padding_bottom,
        cell_h,
    );
    let to_cell = |pos: f32, pad: u32, cell: u32, count: u16| -> u16 {
        let term = (f64::from(pos) - f64::from(pad)).max(0.0);
        ((term / f64::from(cell)) as u16).min(count - 1)
    };
    CellPos {
        x: to_cell(event.x, size.padding_left, cell_w, cols),
        y: to_cell(event.y, size.padding_top, cell_h, rows),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(button: Option<MouseButton>, action: MouseAction) -> MouseEvent {
        MouseEvent {
            action,
            button,
            ..MouseEvent::default()
        }
    }

    const ACTIONS: [MouseAction; 3] = [
        MouseAction::Press,
        MouseAction::Release,
        MouseAction::Motion,
    ];

    #[test]
    fn should_report_none_mode_never_reports() {
        // Ghostty: mouse_encode.zig "shouldReport: none mode never reports".
        for a in ACTIONS {
            assert!(!should_report(
                &ev(Some(MouseButton::Left), a),
                MouseTracking::None
            ));
        }
    }

    #[test]
    fn should_report_x10_reports_only_left_middle_right_press() {
        // Ghostty: mouse_encode.zig "shouldReport: x10 reports only left/middle/right press".
        use MouseButton::*;
        for b in [Left, Middle, Right] {
            assert!(should_report(
                &ev(Some(b), MouseAction::Press),
                MouseTracking::X10
            ));
        }
        let x10 = MouseTracking::X10;
        assert!(!should_report(&ev(Some(Left), MouseAction::Release), x10));
        assert!(!should_report(&ev(Some(Left), MouseAction::Motion), x10));
        assert!(!should_report(&ev(Some(Four), MouseAction::Press), x10));
        assert!(!should_report(&ev(None, MouseAction::Press), x10));
    }

    #[test]
    fn should_report_normal_reports_press_and_release_but_not_motion() {
        // Ghostty: mouse_encode.zig "shouldReport: normal reports press and release but not motion".
        let n = MouseTracking::Normal;
        let left = Some(MouseButton::Left);
        assert!(should_report(&ev(left, MouseAction::Press), n));
        assert!(should_report(&ev(left, MouseAction::Release), n));
        assert!(!should_report(&ev(left, MouseAction::Motion), n));
    }

    #[test]
    fn should_report_button_mode_requires_a_button() {
        // Ghostty: mouse_encode.zig "shouldReport: button mode requires a button".
        for a in ACTIONS {
            assert!(should_report(
                &ev(Some(MouseButton::Left), a),
                MouseTracking::Button
            ));
            assert!(!should_report(&ev(None, a), MouseTracking::Button));
        }
    }

    #[test]
    fn should_report_any_mode_reports_everything() {
        // Ghostty: mouse_encode.zig "shouldReport: any mode reports everything".
        for a in ACTIONS {
            assert!(should_report(
                &ev(Some(MouseButton::Left), a),
                MouseTracking::Any
            ));
        }
        assert!(should_report(
            &ev(None, MouseAction::Motion),
            MouseTracking::Any
        ));
    }
}
