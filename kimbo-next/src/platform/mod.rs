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
