//! Platform-specific window work that gpui does not cover.

#[cfg(target_os = "macos")]
mod command_keys;
#[cfg(target_os = "macos")]
mod macos;

#[cfg(target_os = "macos")]
pub use command_keys::end_composition_on_command_keys;

#[cfg(target_os = "macos")]
pub use macos::{apply_vibrancy, Material};
