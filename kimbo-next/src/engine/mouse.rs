//! Mouse reports for the program, shared by every engine: kimbo-vt's
//! encoder, fed the mouse mode the engine tracks.

use kimbo_vt::input::{
    encode_mouse, Mods, MouseAction as VtMouseAction, MouseButton as VtMouseButton, MouseEvent,
    MouseFormat, MouseOptions, MouseSize, MouseTracking,
};

use super::{MouseAction, MouseButton, MouseInput};

/// Append the report for `ev` if `tracking` asks for it, in `format`.
/// `cell_px` is the cell size in pixels and `grid` the size in cells; the
/// grid starts at pixel (0, 0) with no padding. Motion is not deduplicated
/// here (the view keeps the last reported cell). Returns whether it wrote
/// anything.
pub fn encode_mouse_with(
    ev: &MouseInput,
    tracking: MouseTracking,
    format: MouseFormat,
    cell_px: (u16, u16),
    grid: (u16, u16),
    out: &mut Vec<u8>,
) -> bool {
    let start = out.len();
    let (cw, ch) = (u32::from(cell_px.0), u32::from(cell_px.1));
    let opts = MouseOptions {
        tracking,
        format,
        size: MouseSize {
            screen_width: u32::from(grid.0) * cw,
            screen_height: u32::from(grid.1) * ch,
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
    encode_mouse(&event, &opts, None, out);
    out.len() > start
}
