//! Kimbo on GPUI. Every GPUI call stays behind Kimbo's own modules so GPUI
//! upgrades are batched in one place.

mod window;

use gpui::TaskExt as _;
// Themes come from kimbo-config (`JsonTheme`); the title bar work in later
// spike tasks reads them. Linked now so the path dependency is built and
// checked from the start.
use kimbo_config as _;

pub use window::{main_window_options, open_main_window, KimboWindow};

/// Starts the app and opens the main window. Blocks until the app quits.
pub fn run() {
    gpui_platform::application().run(|cx| {
        open_main_window(cx).detach_and_log_err(cx);
        cx.activate(true);
    });
}
