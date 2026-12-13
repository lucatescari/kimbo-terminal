//! The main window. Task 3 of spike 1a fills in the title bar; for now the
//! root view draws an empty element.

use gpui::prelude::*;
use gpui::{
    div, px, size, App, Bounds, Result, Task, TitlebarOptions, Window, WindowBounds, WindowHandle,
    WindowOptions,
};

/// Title the window reports to the OS (Mission Control, Window menu).
const WINDOW_TITLE: &str = "Kimbo";

/// Root view of every Kimbo window.
pub struct KimboWindow;

impl Render for KimboWindow {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full()
    }
}

/// Options for the main window: titled, with a transparent title bar so the
/// content view fills the whole frame.
pub fn main_window_options(cx: &App) -> WindowOptions {
    let bounds = Bounds::centered(None, size(px(900.0), px(600.0)), cx);
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some(WINDOW_TITLE.into()),
            appears_transparent: true,
            traffic_light_position: None,
        }),
        ..Default::default()
    }
}

/// Opens the main window. gpui 0.3.0 opens windows asynchronously
/// (`App::open_window` returns a `Task`), so the handle arrives through the
/// returned task once the executor runs it.
pub fn open_main_window(cx: &mut App) -> Task<Result<WindowHandle<KimboWindow>>> {
    let options = main_window_options(cx);
    cx.open_window(options, |_window, cx| cx.new(|_cx| KimboWindow))
}
