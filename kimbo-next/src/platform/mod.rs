//! Platform-specific window work that gpui does not cover.

#[cfg(target_os = "macos")]
mod command_keys;
#[cfg(target_os = "macos")]
mod macos;
/// The blur probe (`KIMBO_NEXT_BLUR_PROBE`), spike 1c.
#[cfg(target_os = "macos")]
pub mod scrim_probe;

#[cfg(target_os = "macos")]
pub use command_keys::end_composition_on_command_keys;

#[cfg(target_os = "macos")]
pub use macos::{apply_vibrancy, Material};

/// Shows AppKit's standard About panel (name, version and icon from the
/// bundle), as today's Kimbo > About does. Does nothing off the main
/// thread (gpui's test platform runs tests on worker threads) and on other
/// platforms.
pub fn show_about_panel() {
    #[cfg(target_os = "macos")]
    macos::show_about_panel();
}
