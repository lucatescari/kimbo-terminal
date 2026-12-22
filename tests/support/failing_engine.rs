//! An engine that panics when the output says so, for tests of what the
//! app does then.

use std::time::Instant;

use kimbo::engine::*;
use kimbo_core::grid::Grid;

/// Output that makes [`FailingEngine`] panic.
pub const FAIL: &[u8] = b"fail-now";

/// Kimbo's own engine, but for [`FAIL`].
pub struct FailingEngine(pub Box<dyn TerminalEngine>);

macro_rules! same {
    ($(fn $name:ident(&self $(, $arg:ident: $ty:ty)*) $(-> $out:ty)?;)*) => {
        $(fn $name(&self $(, $arg: $ty)*) $(-> $out)? { self.0.$name($($arg),*) })*
    };
}

macro_rules! same_mut {
    ($(fn $name:ident(&mut self $(, $arg:ident: $ty:ty)*) $(-> $out:ty)?;)*) => {
        $(fn $name(&mut self $(, $arg: $ty)*) $(-> $out)? { self.0.$name($($arg),*) })*
    };
}

impl Grid for FailingEngine {
    same! {
        fn size(&self) -> (u16, u16);
        fn read_row(&self, y: isize, out: &mut RenderRow) -> bool;
        fn history_len(&self) -> usize;
        fn row_id_at(&self, y: isize) -> Option<RowId>;
        fn row_y(&self, id: RowId) -> Option<isize>;
        fn command_input(&self) -> Option<((isize, u16), (isize, u16))>;
        fn alt_screen(&self) -> bool;
        fn cursor_pos(&self) -> (u16, u16);
    }
}

impl TerminalEngine for FailingEngine {
    fn feed(&mut self, bytes: &[u8]) {
        assert!(
            !bytes.windows(FAIL.len()).any(|w| w == FAIL),
            "a test makes the engine fail"
        );
        self.0.feed(bytes);
    }

    same! {
        fn hyperlink_uri(&self, id: u32) -> Option<String>;
        fn prompt_starts(&self) -> Vec<isize>;
        fn cursor(&self) -> EngineCursor;
        fn synchronized(&self) -> bool;
        fn encode_key(&self, key: &KeyInput, out: &mut Vec<u8>) -> bool;
        fn encode_paste(&self, text: &str, out: &mut Vec<u8>);
        fn paste_presses_return(&self, text: &str) -> bool;
        fn encode_mouse(&self, ev: &MouseInput, out: &mut Vec<u8>) -> bool;
        fn mouse_mode(&self) -> (MouseTracking, MouseFormat);
        fn alternate_scroll(&self) -> bool;
        fn colors(&self) -> EngineResolvedColors;
        fn memory_bytes(&self) -> usize;
        fn capabilities(&self) -> EngineCaps;
        fn image_hold(&self) -> Option<u64>;
    }

    same_mut! {
        fn resize(&mut self, cols: u16, rows: u16, cell_px: (u16, u16));
        fn take_damage(&mut self) -> EngineDamage;
        fn take_pty_output(&mut self) -> Vec<u8>;
        fn drain_events(&mut self, out: &mut Vec<EngineEvent>);
        fn end_synchronized(&mut self);
        fn set_theme_colors(&mut self, colors: &EngineColors);
        fn set_visible(&mut self, visible: bool);
        fn hibernate(&mut self) -> usize;
        fn drop_decoded(&mut self);
        fn clear_buffer(&mut self);
        fn set_cursor_default(&mut self, shape: CursorShape, blinking: bool);
        fn set_scrollback_lines(&mut self, lines: usize);
        fn advance_for_image(&mut self, id: u64, rows: u16, fallback: Option<&str>);
        fn set_image_cell(&mut self, cell: (f32, f32));
        fn expire_image_hold(&mut self, now: Instant) -> Option<Instant>;
    }
}
